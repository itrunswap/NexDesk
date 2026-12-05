import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart' show ThemeMode;
import 'package:flutter/services.dart';

import '../connection/video_quality.dart';
import '../devices/device_history.dart';
import '../lan/native_collaboration.dart';
import '../lan/native_desktop.dart';
import '../lan/remote_surface.dart';
import '../lan/session_window.dart';
import '../preview/native_preview.dart';
import '../settings/workspace_preferences.dart';
import '../session/session_controller.dart';
import '../session/session_display_controller.dart';
import '../session/session_display_modes.dart';

enum WallPresentation { hidden, synchronized, thumbnail, full }

final class WallSession extends ChangeNotifier
    implements SessionDisplayController {
  WallSession(this.native, this.launch)
    : preferredQuality =
          launch.preset.quality ??
          launch.preferences.videoQuality(launch.settings.videoQuality),
      scale =
          SurfaceScale.values[launch.preset.scale?.clamp(
                0,
                SurfaceScale.values.length - 1,
              ) ??
              (launch.preferences.enabled('actual_pixels') ? 1 : 0)],
      zoomPercent = launch.preset.zoomPercent,
      liftShadows = launch.preset.liftShadows ?? false,
      controlPaused = launch.controlPaused,
      fullscreen =
          launch.preset.fullscreen ?? launch.preferences.enabled('fullscreen');

  static const _thumbnail = VideoQuality(
    profile: VideoProfile.smooth,
    fps: 10,
    resolution: StreamResolution.hd,
    maxMbps: 3,
  );

  final NativeDesktop native;
  @override
  final SessionWindowLaunch launch;
  @override
  int get viewer => launch.viewer;
  String get label => launch.label;
  SessionTarget get target =>
      sessionTarget(launch.origin, launch.address, launch.port);
  @override
  WorkspacePreferences get preferences => launch.preferences;
  @override
  NativeCollaboration? get collaboration => native.collaboration;

  @override
  PreviewState get frames => _session.frames;
  set frames(PreviewState value) => _session.frames = value;
  @override
  DesktopInfo get info => _session.info;
  set info(DesktopInfo value) => _session.info = value;
  late final _session = SessionController(native, byId: launch.origin != null)
    ..attach(viewer);
  @override
  VideoQuality preferredQuality;
  @override
  VideoQuality? appliedQuality;
  @override
  SurfaceScale scale;
  @override
  final measurements = SurfaceMeasurements();
  bool _initializedSharpness = false;
  @override
  bool setSharpness(int percent) =>
      !_disposed &&
      !handoff &&
      !inWindow &&
      native.preview.setSharpness(viewer, percent);
  @override
  int? zoomPercent;
  @override
  bool liftShadows;
  bool controlPaused, fullscreen;
  int? texture;
  int? get grant => _session.toolbar.grant;
  set grant(int? value) => _session.toolbar = (grant: value, volume: volume);
  @override
  int get volume => _session.toolbar.volume;
  int _lastVolume = 100;
  bool _volumeInitialized = false;
  bool _disposed = false, _textureChanging = false;
  bool handoff = false, inWindow = false;
  bool _closedDuringHandoff = false;
  String? textureIssue;
  WallPresentation _presentation = WallPresentation.hidden;
  bool _visible = true;
  bool _qualitySyncPending = false;
  int _manualQualityRequests = 0;
  @override
  bool get changingQuality => _manualQualityRequests != 0;
  SessionDisplayModes? _displayModes;
  SessionDisplayModes get displayModes =>
      _displayModes ??= SessionDisplayModes(this);
  VideoQuality? _sentQuality;
  Future<void> _presetTail = Future.value();

  @override
  bool get ready => _session.ready;
  @override
  bool quickDisplays = false;
  @override
  void setQuickDisplays(bool value) {
    quickDisplays = value;
    notifyListeners();
  }

  @override
  bool showMediaStatus = false;
  @override
  void setMediaStatusVisible(bool value) {
    showMediaStatus = value;
    notifyListeners();
  }

  @override
  bool get displayAvailable => !_disposed && ready && !handoff && !inWindow;

  @override
  void setLiftShadows(bool value) {
    if (!displayAvailable) return;
    liftShadows = value;
    remember();
    notifyListeners();
  }

  @override
  bool get switchingDisplay => _session.switchingDisplay;
  @override
  bool get canControl =>
      ready &&
      info.canInput &&
      !info.mediaInterrupted &&
      !controlPaused &&
      !handoff &&
      !inWindow &&
      !switchingDisplay;
  bool get acceptsWallInput =>
      canControl && _presentation != WallPresentation.hidden;
  bool get canSendFiles =>
      ready &&
      collaboration != null &&
      ((grant ?? 0) &
              (CollaborationCapability.fileRead.bit |
                  CollaborationCapability.fileWrite.bit) !=
          0);
  @override
  bool allows(CollaborationCapability capability) =>
      ready && (grant ?? 0) & capability.bit != 0;
  String get routeLabel => switch (info.route) {
    'relay' => '中继',
    'direct' => '直连',
    _ when launch.origin == null && ready => '直连',
    _ => '—',
  };
  String get fpsLabel => ready && info.decodeFps != null
      ? '${info.decodeFps!.round()} fps'
      : '— fps';
  String get rttLabel =>
      ready && info.rttMs != null ? '${info.rttMs!.round()} ms' : '— ms';
  String? get issue => _session.issue;

  void poll({bool inspectHidden = false}) {
    if (inWindow || handoff || _disposed) return;
    final visible = _presentation != WallPresentation.hidden;
    final update = _session.refresh(details: visible || inspectHidden);
    if (update.lostReady) {
      _session.quality.invalidate();
      _sentQuality = null;
      appliedQuality = null;
    }
    if (!visible) {
      if (update.changed) notifyListeners();
      return;
    }
    if (update.releaseInput) release();
    if (ready && grant != null) {
      final sourceChanged =
          _presentation == WallPresentation.full &&
          update.sourceChanged &&
          (preferredQuality.fps == 0 || preferredQuality.fps > 60);
      if (update.gainedGrant || sourceChanged) {
        _session.quality.invalidate();
        _sentQuality = null;
        _syncQuality();
      }
      if (!_volumeInitialized && allows(CollaborationCapability.audio)) {
        _volumeInitialized = true;
        final initial =
            launch.preset.volume ??
            (preferences.enabled('play_sound', defaultValue: true)
                ? volume
                : 0);
        if (initial != volume) {
          unawaited(
            setVolume(
              initial,
              remember: false,
            ).onError<CollaborationIssue>((_, _) {}),
          );
        }
      }
    }
    if (update.changed) notifyListeners();
  }

  void present(WallPresentation mode) {
    if (_disposed || handoff || inWindow) return;
    if (_presentation == mode &&
        _visible == (mode != WallPresentation.hidden)) {
      return;
    }
    final wasFull = _presentation == WallPresentation.full;
    _session.quality.resetRetry();
    if (wasFull != (mode == WallPresentation.full)) {
      _session.quality.invalidate();
      _sentQuality = null;
      appliedQuality = null;
    }
    _presentation = mode;
    if (wasFull && mode != WallPresentation.full) release();
    _setVisible(mode != WallPresentation.hidden);
    unawaited(_syncTexture());
    if (mode != WallPresentation.hidden) {
      poll();
      _syncQuality();
    }
  }

  void _setVisible(bool visible) {
    if (_visible == visible) return;
    _visible = visible;
    native.preview.setVideoVisible(viewer, visible);
  }

  bool get _wantsTexture =>
      !_disposed &&
      !inWindow &&
      !handoff &&
      (_presentation == WallPresentation.thumbnail ||
          _presentation == WallPresentation.full) &&
      textureIssue == null;

  Future<void> _syncTexture() async {
    if (_textureChanging) return;
    _textureChanging = true;
    try {
      while (_wantsTexture != (texture != null)) {
        if (_wantsTexture) {
          try {
            if (!_initializedSharpness) {
              final initial = preferences.get<int>('sharpness') ?? 100;
              if (initial != 100) setSharpness(initial);
              _initializedSharpness = true;
            }
            texture = await native.preview.attachTexture(
              viewer,
              accelerated: preferences.enabled(
                'accelerated_rendering',
                defaultValue: true,
              ),
              onFallback: (replacement) {
                if (!_disposed && _wantsTexture && texture != null) {
                  texture = replacement;
                  notifyListeners();
                }
              },
            );
          } on PlatformException {
            textureIssue = '无法创建远控视频纹理。';
          } on MissingPluginException {
            textureIssue = '当前桌面构建缺少视频纹理。';
          }
          if (texture == null) textureIssue ??= '无法创建远控视频纹理。';
        } else {
          texture = null;
          await native.preview.detachTexture(viewer);
        }
      }
    } finally {
      _textureChanging = false;
      if (!_disposed) notifyListeners();
    }
  }

  @override
  Future<bool> setRenderingAcceleration(bool enabled) async {
    if (_disposed || !_wantsTexture || texture == null || _textureChanging) {
      return false;
    }
    _textureChanging = true;
    try {
      final replacement = await native.preview.setRenderingAcceleration(
        viewer,
        enabled,
      );
      if (_disposed || replacement == null) return false;
      texture = replacement;
      return true;
    } finally {
      _textureChanging = false;
      if (!_disposed) {
        notifyListeners();
        unawaited(_syncTexture());
      }
    }
  }

  void retryTexture() {
    textureIssue = null;
    unawaited(_syncTexture());
  }

  void _syncQuality() {
    if (_disposed ||
        _qualitySyncPending ||
        _session.quality.waiting ||
        grant == null ||
        !ready ||
        _presentation == WallPresentation.hidden ||
        handoff ||
        inWindow) {
      return;
    }
    _qualitySyncPending = true;
    unawaited(
      _session.quality.run(() async {
        _qualitySyncPending = false;
        if (_disposed ||
            handoff ||
            inWindow ||
            !ready ||
            _presentation == WallPresentation.hidden) {
          return;
        }
        final thumbnail = _presentation != WallPresentation.full;
        final requested = thumbnail ? _thumbnail : preferredQuality;
        if (_sentQuality?.matches(requested) == true) return;
        final revision = _session.quality.revision;
        try {
          final applied = await _requestQuality(requested);
          if (_disposed || revision != _session.quality.revision) return;
          _sentQuality = requested;
          _session.quality.resetRetry();
          if (!thumbnail) appliedQuality = applied;
        } on CollaborationIssue catch (error) {
          if (_disposed || revision != _session.quality.revision) return;
          _sentQuality = null;
          if (!handoff &&
              !inWindow &&
              _presentation != WallPresentation.hidden &&
              error.transient) {
            _session.quality.retry(_syncQuality);
          }
        }
        if (!_disposed) notifyListeners();
      }),
    );
  }

  Future<VideoQuality> _requestQuality(VideoQuality requested) async {
    final backend = collaboration;
    if (backend == null) throw const CollaborationIssue('unavailable');
    return backend.setQuality(viewer, requested);
  }

  @override
  Future<VideoQuality> changeQuality(VideoQuality requested) {
    if (!displayAvailable) {
      return Future.error(const CollaborationIssue('disconnected'));
    }
    ++_manualQualityRequests;
    notifyListeners();
    return _session.quality
        .run(() async {
          if (_disposed || !ready || handoff || inWindow) {
            throw const CollaborationIssue('disconnected');
          }
          final revision = _session.quality.revision;
          final applied = await _requestQuality(requested);
          if (!_disposed && !inWindow) {
            _session.quality.resetRetry();
            preferredQuality = requested;
            if (ready &&
                revision == _session.quality.revision &&
                _presentation == WallPresentation.full) {
              _sentQuality = requested;
              appliedQuality = applied;
            } else {
              _sentQuality = null;
              _syncQuality();
            }
            remember();
            notifyListeners();
          }
          return applied;
        })
        .whenComplete(() {
          --_manualQualityRequests;
          if (!_disposed) notifyListeners();
        });
  }

  @override
  Future<void> setVolume(int level, {bool remember = true}) async {
    final backend = collaboration;
    if (backend == null || !allows(CollaborationCapability.audio)) return;
    if (volume > 0) _lastVolume = volume;
    await backend.request(viewer, {'operation': 'volume', 'level': level});
    if (_disposed || inWindow) return;
    updateVolume(level, remember: remember);
  }

  void updateVolume(int level, {bool remember = true}) {
    if (level > 0) _lastVolume = level;
    _session.setVolume(level);
    if (remember) this.remember();
    notifyListeners();
  }

  Future<void> toggleMute() => setVolume(volume == 0 ? _lastVolume : 0);

  @override
  void release() => _session.release();

  @override
  void selectDisplay(String id) {
    if (_disposed || handoff || inWindow) return;
    _session.selectDisplay(id, notifyListeners);
  }

  void toggleControl() => setControlPaused(!controlPaused);

  void setControlPaused(bool paused) {
    if (controlPaused == paused) return;
    release();
    controlPaused = paused;
    notifyListeners();
  }

  @override
  void setScale(SurfaceScale value, {int? percent}) {
    if (_disposed || handoff || inWindow) return;
    release();
    scale = value;
    zoomPercent = percent;
    remember();
    notifyListeners();
  }

  SavedSessionPreset get _preset => SavedSessionPreset(
    fullscreen: fullscreen,
    scale: scale.index,
    zoomPercent: zoomPercent,
    liftShadows: liftShadows,
    quality: preferredQuality,
    volume: _volumeInitialized ? volume : launch.preset.volume,
  );

  void remember() {
    final identity = launch.identity ?? info.identity;
    if (!preferences.rememberPresets || identity == null) return;
    final preset = _preset;
    _presetTail = _presetTail
        .then((_) => preset.save(native, launch.origin, identity))
        .onError<StateError>((_, _) {});
  }

  Future<bool> openWindow({ThemeMode Function()? appearance}) async {
    if (_disposed || !ready || inWindow || handoff) return false;
    handoff = true;
    _session.quality.resetRetry();
    _closedDuringHandoff = false;
    release();
    notifyListeners();
    // The independent window attaches the same live viewer in its own engine.
    await _session.quality.settled;
    if (_disposed) return false;
    _setVisible(true);
    final theme = appearance?.call();
    final detached = SessionWindowLaunch(
      viewer: viewer,
      address: launch.address,
      port: launch.port,
      origin: launch.origin,
      settings: launch.settings,
      preferences: theme == null
          ? preferences
          : preferences.withThemeMode(theme),
      permissions: launch.permissions,
      saved: launch.saved,
      identity: launch.identity ?? info.identity,
      displayName: label,
      preset: _preset,
      fromWall: true,
      controlPaused: controlPaused,
    );
    final opened = await SessionWindow.open(detached, '邻窗 Twinsill · $label');
    if (_disposed) return opened;
    handoff = false;
    inWindow = opened && !_closedDuringHandoff;
    _sentQuality = null;
    if (inWindow) {
      _presentation = WallPresentation.hidden;
      unawaited(_syncTexture());
    } else {
      _setVisible(_presentation != WallPresentation.hidden);
      _syncQuality();
    }
    notifyListeners();
    return inWindow;
  }

  void reclaimWindow() {
    if (handoff) {
      _closedDuringHandoff = true;
      return;
    }
    handoff = false;
    inWindow = false;
    _presentation = WallPresentation.hidden;
    _sentQuality = null;
    _setVisible(false);
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _displayModes?.dispose();
    if (!inWindow) {
      release();
      unawaited(native.preview.stop(viewer));
    }
    _session.clear();
    super.dispose();
  }
}
