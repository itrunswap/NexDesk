import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/video_quality.dart';
import '../preview/native_preview.dart';
import '../settings/workspace_preferences.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'connection_password.dart';
import '../session/display_preview_bar.dart';
import '../session/floating_control_menu.dart';
import '../session/session_controller.dart';
import '../session/session_control_bar.dart';
import '../session/session_display_menu.dart';
import '../session/session_display_controller.dart';
import '../session/session_display_modes.dart';
import '../session/session_media_status.dart';
import 'native_collaboration.dart';
import 'native_desktop.dart';
import 'remote_surface.dart';
import 'session_status.dart';
import 'session_window.dart';

class LanSessionScreen extends StatefulWidget {
  const LanSessionScreen({
    super.key,
    required this.native,
    required this.launch,
  });

  final NativeDesktop native;
  final SessionWindowLaunch launch;

  @override
  State<LanSessionScreen> createState() => _LanSessionScreenState();
}

class _LanSessionScreenState extends State<LanSessionScreen>
    with WidgetsBindingObserver
    implements SessionDisplayController {
  final _focus = FocusNode(debugLabel: 'remote desktop');
  int? _viewer, _texture;
  final _poller = SessionPoller();
  late final _session = SessionController(
    widget.native,
    byId: widget.launch.origin != null,
  );
  String? _issue;
  PreviewState get _frames => _session.frames;
  DesktopInfo get _info => _session.info;
  late bool _canUseSaved = widget.launch.saved && _preferences.savePasswords;
  bool _askingPassword = false;
  bool _qualityDefaultsDone = false;
  bool _qualityPending = false;
  Future<VideoQuality>? _defaultRequest;
  int _manualQualityRequests = 0;
  @override
  bool get changingQuality => _manualQualityRequests != 0;
  VideoQuality? _applied;
  ToolbarState get _toolbar => _session.toolbar;
  late SessionDisplayModes _modes;
  String? _checkedDisplay;
  bool get _switching => _session.switchingDisplay;
  late SurfaceScale _scale =
      SurfaceScale.values[widget.launch.preset.scale?.clamp(
            0,
            SurfaceScale.values.length - 1,
          ) ??
          (_preferences.enabled('actual_pixels') ? 1 : 0)];
  late bool _liftShadows = widget.launch.preset.liftShadows ?? false;
  late int? _zoomPercent = widget.launch.preset.zoomPercent;
  @override
  final measurements = SurfaceMeasurements();
  @override
  bool setSharpness(int percent) =>
      mounted &&
      _viewer != null &&
      widget.native.preview.setSharpness(_viewer!, percent);
  late VideoQuality _videoQuality =
      widget.launch.preset.quality ??
      _preferences.videoQuality(widget.launch.settings.videoQuality);
  int? _volume;
  bool _volumeApplied = false;
  final _localShortcuts = <PhysicalKeyboardKey>{};
  Future<void> _presetWrites = Future.value();
  bool _full = false;
  bool _showMediaStatus = false;
  bool _menuOpen = false;
  late bool _controlPaused = widget.launch.controlPaused;
  late bool _ownsViewer = !widget.launch.fromWall;
  bool _videoVisible = true;
  bool _confirmingClose = false;
  bool _closing = false;
  WorkspacePreferences get _preferences => widget.launch.preferences;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    SessionWindow.onCloseRequested(_confirmClose);
    _viewer = widget.launch.viewer;
    _session.attach(widget.launch.viewer);
    _startModes();
    unawaited(_attach(widget.launch.viewer));
    if (widget.launch.preset.fullscreen ?? _preferences.enabled('fullscreen')) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _viewer != null) unawaited(_fullscreen(true));
      });
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) {
      _focus.unfocus();
      _release();
    }
    final visible = switch (state) {
      AppLifecycleState.hidden ||
      AppLifecycleState.paused ||
      AppLifecycleState.detached => false,
      _ => true,
    };
    if (_videoVisible != visible) {
      _videoVisible = visible;
      if (_viewer case final viewer?) {
        widget.native.preview.setVideoVisible(viewer, visible);
        if (_texture != null) _pollSession(viewer);
      }
    }
  }

  Future<void> _reconnect() async {
    if (_viewer != null || _askingPassword) return;
    _askingPassword = true;
    final password = await askConnectionPassword(
      context,
      target: _targetLabel,
      saved: _canUseSaved,
      offersCollaboration: widget.native.collaboration != null,
      permissions:
          widget.launch.permissions ?? widget.launch.settings.permissions,
      allowRemember: _preferences.savePasswords,
    );
    _askingPassword = false;
    if (!mounted || password == null) return;
    final id = widget.native.connectTarget(
      widget.launch.address,
      widget.launch.port,
      widget.launch.origin,
      password,
      forceRelay: widget.launch.settings.forceRelay,
    );
    if (id == 0) {
      setState(() => _issue = '请输入有效的连接密码。');
      return;
    }
    _ownsViewer = true;
    setState(() {
      _viewer = id;
      _issue = null;
      _session.attach(id);
      _resetQualityDefaults();
      _volumeApplied = false;
    });
    _startModes();
    await _attach(id);
  }

  void _startModes() {
    _checkedDisplay = null;
    _modes = SessionDisplayModes(this)..addListener(_modesChanged);
  }

  void _modesChanged() {
    if (mounted) setState(() {});
  }

  Future<void> _attach(int id) async {
    final initial = _preferences.get<int>('sharpness') ?? 100;
    if (!widget.launch.fromWall && initial != 100) setSharpness(initial);
    widget.native.preview.setVideoVisible(id, _videoVisible);
    try {
      final texture = await widget.native.preview.attachTexture(
        id,
        accelerated: _preferences.enabled(
          'accelerated_rendering',
          defaultValue: true,
        ),
        onFallback: (texture) {
          if (mounted && _viewer == id && _texture != null) {
            setState(() => _texture = texture);
          }
        },
      );
      if (!mounted || _viewer != id) {
        await widget.native.preview.detachTexture(id);
        return;
      }
      if (texture == null) {
        _attachmentFailed('无法创建远控视频纹理。');
        return;
      }
      _ownsViewer = true;
      setState(() => _texture = texture);
      _focus.requestFocus();
      _pollSession(id);
    } on PlatformException {
      if (mounted && _viewer == id) _attachmentFailed('无法创建远控视频纹理。');
    } on MissingPluginException {
      if (mounted && _viewer == id) _attachmentFailed('当前桌面构建缺少视频纹理。');
    }
  }

  @override
  Future<bool> setRenderingAcceleration(bool enabled) async {
    final id = _viewer;
    if (id == null || _texture == null) return false;
    final texture = await widget.native.preview.setRenderingAcceleration(
      id,
      enabled,
    );
    if (!mounted || _viewer != id || texture == null) return false;
    setState(() => _texture = texture);
    return true;
  }

  void _attachmentFailed(String issue) {
    final adopted = _ownsViewer;
    _stop(issue);
    if (!adopted) unawaited(SessionWindow.close());
  }

  void _pollSession(int id) {
    final interval = _videoVisible
        ? const Duration(milliseconds: 100)
        : const Duration(seconds: 1);
    _poller.start(interval, () => _refresh(id));
  }

  void _refresh(int id) {
    if (_viewer != id) return;
    final update = _session.refresh();
    if (update.reconnecting) {
      _resetQualityDefaults();
      _applied = null;
      _modes.leaveView();
      _checkedDisplay = null;
    }
    if (_session.issue case final error?) {
      if (_frames.status == 14) _canUseSaved = false;
      _stop(error);
      return;
    }
    if (_session.ready) {
      if (_info.savedCredentials case final saved?) {
        _canUseSaved = saved && _preferences.savePasswords;
      }
      if (!_qualityDefaultsDone || !_volumeApplied) {
        _applySessionDefaults(id, _toolbar);
      }
    }
    if (update.releaseInput) _release();
    if (!update.changed) return;
    setState(() {});
    if (_modes.supported &&
        !_modes.busy &&
        _modes.preview == null &&
        _checkedDisplay != _info.selected) {
      _checkedDisplay = _info.selected;
      unawaited(_modes.load(autoMatch: View.of(context).display.size));
    }
  }

  void _applySessionDefaults(int viewer, ToolbarState toolbar) {
    final native = widget.native.collaboration;
    if (native == null) {
      _qualityDefaultsDone = true;
      _volumeApplied = true;
      return;
    }
    final capabilities = toolbar.grant;
    if (capabilities == null) return;
    if (!_volumeApplied) {
      _volumeApplied = true;
      final level =
          _volume ??
          widget.launch.preset.volume ??
          (_preferences.enabled('play_sound', defaultValue: true)
              ? toolbar.volume
              : 0);
      if (capabilities & CollaborationCapability.audio.bit != 0 &&
          level != toolbar.volume) {
        unawaited(
          native
              .request(viewer, {'operation': 'volume', 'level': level})
              .then<void>((_) {})
              .onError<CollaborationIssue>((_, _) {}),
        );
      }
    }
    if (_qualityDefaultsDone ||
        _qualityPending ||
        _session.quality.waiting ||
        _menuOpen) {
      return;
    }
    _qualityPending = true;
    final epoch = _session.quality.revision;
    final quality = _videoQuality;
    bool current() => _viewer == viewer && epoch == _session.quality.revision;
    final request = _defaultRequest = native.setQuality(viewer, quality);
    unawaited(
      request
          .then<void>((applied) {
            if (!mounted || !current()) return;
            setState(() {
              _qualityDefaultsDone = true;
              _applied = applied;
            });
            if (!applied.matches(quality)) {
              NdToastOverlay.show(context, '被控端只应用了部分画质设置。');
            }
          })
          .onError<CollaborationIssue>((error, _) {
            if (!mounted || !current()) return;
            if (error.transient && _session.quality.retry(() {}, limit: 3)) {
              return;
            }
            _qualityDefaultsDone = true;
            NdToastOverlay.show(context, '被控端未确认默认画质。${error.message}');
          })
          .whenComplete(() {
            if (identical(_defaultRequest, request)) _defaultRequest = null;
            if (mounted && current()) _qualityPending = false;
          }),
    );
  }

  void _resetQualityDefaults({bool confirmed = false}) {
    _session.quality.invalidate();
    _qualityPending = false;
    _qualityDefaultsDone = confirmed;
  }

  void _rememberSession() {
    final identity = widget.launch.identity ?? _info.identity;
    if (!_preferences.rememberPresets || identity == null) return;
    final preset = SavedSessionPreset(
      fullscreen: _full,
      scale: _scale.index,
      zoomPercent: _zoomPercent,
      liftShadows: _liftShadows,
      quality: _videoQuality,
      volume: _volume ?? widget.launch.preset.volume,
    );
    final native = widget.native;
    final origin = widget.launch.origin;
    _presetWrites = _presetWrites.then((_) async {
      try {
        await preset.save(native, origin, identity);
      } on StateError {
        if (mounted) {
          NdToastOverlay.show(context, '无法保存此设备的连接预设。');
        }
      }
    });
  }

  void _release() {
    _localShortcuts.clear();
    _session.release();
  }

  void _stop([String? issue]) {
    _resetQualityDefaults();
    if (_viewer != null) {
      _modes.removeListener(_modesChanged);
      _modes.dispose();
    }
    _poller.stop();
    _release();
    if (_full && !_closing) unawaited(_fullscreen(false));
    if (_viewer case final viewer? when _ownsViewer) {
      unawaited(widget.native.preview.stop(viewer));
    }
    setState(() {
      _viewer = null;
      _texture = null;
      _applied = null;
      _session.clear();
      _issue = issue;
      _menuOpen = false;
    });
  }

  Future<void> _confirmClose() async {
    if (_confirmingClose || _closing) return;
    _confirmingClose = true;
    _focus.unfocus();
    _release();
    try {
      if (_viewer case final viewer?
          when sessionError(
                widget.native.preview.inspect(viewer).status,
                byId: widget.launch.origin != null,
              ) ==
              null) {
        final confirmed = await confirmSessionEnd(context, _targetLabel);
        if (!mounted || confirmed != true) return;
      }
      _closing = true;
      _stop();
      if (!await SessionWindow.close() && mounted) {
        _closing = false;
        setState(() => _issue = '会话已结束，无法关闭此窗口，请使用系统关闭按钮。');
      }
    } finally {
      _confirmingClose = false;
    }
  }

  void _selectDisplay(String? display) {
    if (display == null ||
        _viewer == null ||
        _modes.preview != null ||
        _modes.busy) {
      return;
    }
    _localShortcuts.clear();
    _session.selectDisplay(display, () {
      if (mounted) setState(() {});
    });
  }

  void _shortcut(List<int> keys) {
    final viewer = _viewer;
    if (viewer == null || !canControl) {
      return;
    }
    for (final key in keys) {
      widget.native.send(
        viewer,
        DesktopAction.key,
        generation: _info.generation,
        code: key,
        down: true,
      );
    }
    for (final key in keys.reversed) {
      widget.native.send(
        viewer,
        DesktopAction.key,
        generation: _info.generation,
        code: key,
      );
    }
  }

  Future<void> _fullscreen(bool enabled, {bool remember = false}) async {
    _release();
    try {
      await widget.native.preview.setFullscreen(enabled);
      if (mounted) {
        setState(() => _full = enabled);
        if (remember) _rememberSession();
      }
    } on PlatformException {
      if (mounted) {
        NdToastOverlay.show(context, '无法切换全屏。');
      }
    } on MissingPluginException {
      if (mounted) {
        NdToastOverlay.show(context, '当前构建缺少全屏支持。');
      }
    }
  }

  @override
  void dispose() {
    _resetQualityDefaults();
    WidgetsBinding.instance.removeObserver(this);
    SessionWindow.onCloseRequested(null);
    if (_viewer != null) {
      _modes.removeListener(_modesChanged);
      _modes.dispose();
    }
    _poller.stop();
    _release();
    _session.clear();
    if (_full) {
      unawaited(
        widget.native.preview.setFullscreen(false).catchError((Object _) {}),
      );
    }
    if (_viewer case final viewer? when _ownsViewer) {
      unawaited(widget.native.preview.stop(viewer));
    }
    _focus.dispose();
    super.dispose();
  }

  String get _targetLabel => widget.launch.label;
  bool get _controlling =>
      _info.canInput && !_info.mediaInterrupted && !_controlPaused;

  @override
  Widget build(BuildContext context) {
    final viewer = _viewer;
    final texture = _texture;
    final active = _frames.status == 2;
    return Scaffold(
      body: SafeArea(
        child: viewer == null
            ? _login()
            : Focus(
                autofocus: true,
                skipTraversal: true,
                onKeyEvent: (_, event) => _onShortcut(event)
                    ? KeyEventResult.handled
                    : KeyEventResult.ignored,
                child: SessionDisplayMenu(
                  session: this,
                  modes: _modes,
                  independentWindow: true,
                  onOpenChanged: _setMenu,
                  layout: (context, actions, displayBranch) => Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      SessionControlBar(
                        session: this,
                        modes: _modes,
                        label: _targetLabel,
                        displayActions: actions,
                        paused: _controlPaused,
                        fullscreen: _full,
                        onMenuChanged: _setMenu,
                        onToggleControl: _toggleControl,
                        onKeys: _shortcut,
                        onFullscreen: _toggleFullscreen,
                        onEnd: _confirmClose,
                      ),
                      if (_modes.preview != null) DisplayPreviewBar(_modes),
                      Expanded(
                        child: FloatingControlMenu(
                          session: this,
                          modes: _modes,
                          displayBranch: displayBranch,
                          paused: _controlPaused,
                          fullscreen: _full,
                          onOpenChanged: _setMenu,
                          onFullscreen: _toggleFullscreen,
                          onKeys: _shortcut,
                          onEnd: _confirmClose,
                          onToggleControl: _toggleControl,
                          surface: active && texture != null
                              ? _surface(viewer, texture)
                              : _waiting(viewer),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
      ),
    );
  }

  void _toggleControl() {
    _release();
    setState(() => _controlPaused = !_controlPaused);
  }

  void _setMenu(bool open) {
    if (!mounted || _viewer == null || open == _menuOpen) return;
    if (open) _focus.unfocus();
    _release();
    setState(() => _menuOpen = open);
  }

  void _toggleFullscreen() {
    _setMenu(false);
    unawaited(_fullscreen(!_full, remember: true));
  }

  bool _onShortcut(KeyEvent event) {
    if (_menuOpen) return false;
    if (event is KeyUpEvent) return _localShortcuts.remove(event.physicalKey);
    if (event is! KeyDownEvent) {
      return _localShortcuts.contains(event.physicalKey);
    }
    _localShortcuts.remove(event.physicalKey);
    final modifiers = SessionHotkey.activeModifiers();
    for (final action in const [
      SessionShortcut.fullscreen,
      SessionShortcut.windowsSecurity,
      SessionShortcut.nextDisplay,
    ]) {
      final binding = _preferences.shortcut(action);
      if (binding.modifiers != modifiers ||
          binding.key != event.logicalKey.keyId) {
        continue;
      }
      _release();
      switch (action) {
        case SessionShortcut.fullscreen:
          _toggleFullscreen();
        case SessionShortcut.windowsSecurity:
          _shortcut(windowsSecurityKeys);
        case SessionShortcut.nextDisplay:
          if (_frames.status == 2 && _info.displays.length > 1) {
            final current = _info.displays.indexWhere(
              (display) => display.id == _info.selected,
            );
            _selectDisplay(
              _info.displays[(current + 1) % _info.displays.length].id,
            );
          }
        case SessionShortcut.wall || SessionShortcut.synchronize:
          break;
      }
      _localShortcuts.add(event.physicalKey);
      return true;
    }
    return false;
  }

  Widget _surface(int viewer, int texture) {
    final notice =
        _switching ||
        _info.mediaInterrupted ||
        const {
          'display_changed',
          'capture_unavailable',
          'input_unavailable',
        }.contains(_info.notice);
    return Stack(
      fit: StackFit.expand,
      children: [
        ColoredBox(
          color: NexDeskPalette.videoBackdrop,
          child: RemoteSurface(
            send: widget.native.send,
            cursorChanges: widget.native.cursorChanges,
            viewer: viewer,
            texture: texture,
            focus: _focus,
            frameWidth: _frames.width,
            frameHeight: _frames.height,
            generation: _info.generation,
            canInput: !_menuOpen && canControl,
            scale: _scale,
            measurements: measurements,
            zoomPercent: _zoomPercent,
            liftShadows: _liftShadows,
            wheelSpeed: _preferences.wheelSpeed,
            invertWheel: _preferences.enabled('invert_wheel'),
            swapButtons: _preferences.enabled('swap_buttons'),
            forwardShortcuts: _preferences.enabled(
              'forward_shortcuts',
              defaultValue: true,
            ),
            onShortcut: _onShortcut,
          ),
        ),
        if (notice)
          Positioned(
            left: 12,
            right: 12,
            bottom: 12,
            child: Align(
              alignment: Alignment.centerLeft,
              child: IgnorePointer(
                child: Semantics(
                  liveRegion: true,
                  child: NdGlassChip(label: _currentStatus),
                ),
              ),
            ),
          ),
        if (_showMediaStatus && !notice)
          Positioned(
            left: 12,
            right: 12,
            bottom: 12,
            child: Align(
              alignment: Alignment.bottomCenter,
              child: IgnorePointer(child: SessionMediaStatus(session: this)),
            ),
          ),
      ],
    );
  }

  Widget _waiting(int viewer) => Center(
    child: SingleChildScrollView(
      padding: const EdgeInsets.all(NdSpace.xxl),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(_targetLabel, style: Theme.of(context).textTheme.titleLarge),
          const SizedBox(height: NdSpace.md),
          Semantics(liveRegion: true, child: Text(_currentStatus)),
          const SizedBox(height: NdSpace.md),
          if (_frames.status == 12) ...[
            const Text('请与被控端核对设备指纹。'),
            const SizedBox(height: NdSpace.md),
            SelectableText(_info.identity ?? '', textAlign: TextAlign.center),
            const SizedBox(height: NdSpace.md),
            NdButton(
              variant: NdButtonVariant.accent,
              onPressed: () => widget.native.trust(viewer),
              child: const Text('指纹一致，继续连接'),
            ),
          ] else
            const SizedBox.square(
              dimension: 20,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
        ],
      ),
    ),
  );

  @override
  SessionWindowLaunch get launch => widget.launch;
  @override
  int get viewer => _viewer ?? 0;
  @override
  DesktopInfo get info => _info;
  @override
  PreviewState get frames => _frames;
  @override
  WorkspacePreferences get preferences => _preferences;
  @override
  NativeCollaboration? get collaboration => widget.native.collaboration;
  @override
  bool get ready => _viewer != null && _frames.status == 2;
  @override
  bool get displayAvailable => ready && !_closing;
  @override
  bool get switchingDisplay => _switching;
  @override
  bool get canControl =>
      displayAvailable &&
      _controlling &&
      !_switching &&
      !_modes.busy &&
      _modes.preview == null;
  @override
  bool allows(CollaborationCapability c) =>
      displayAvailable && (_toolbar.grant ?? 0) & c.bit != 0;
  @override
  VideoQuality get preferredQuality => _videoQuality;
  @override
  VideoQuality? get appliedQuality => _applied;
  @override
  SurfaceScale get scale => _scale;
  @override
  int? get zoomPercent => _zoomPercent;
  @override
  bool get liftShadows => _liftShadows;
  @override
  bool quickDisplays = false;
  @override
  void setQuickDisplays(bool value) => setState(() => quickDisplays = value);

  @override
  bool get showMediaStatus => _showMediaStatus;
  @override
  void setMediaStatusVisible(bool value) =>
      setState(() => _showMediaStatus = value);
  @override
  void release() => _release();
  @override
  void selectDisplay(String id) => _selectDisplay(id);
  @override
  void setScale(SurfaceScale value, {int? percent}) {
    if (!displayAvailable) return;
    _release();
    setState(() {
      _scale = value;
      _zoomPercent = percent;
    });
    _rememberSession();
  }

  @override
  void setLiftShadows(bool value) {
    setState(() => _liftShadows = value);
    _rememberSession();
  }

  @override
  int get volume => _toolbar.volume;
  @override
  Future<void> setVolume(int level, {bool remember = true}) async {
    if (!allows(CollaborationCapability.audio)) return;
    final id = viewer;
    await collaboration!.request(id, {'operation': 'volume', 'level': level});
    if (mounted && viewer == id) {
      setState(() {
        _volume = level;
        _session.setVolume(level);
      });
      if (remember) _rememberSession();
    }
  }

  @override
  Future<VideoQuality> changeQuality(VideoQuality quality) {
    if (!displayAvailable) {
      return Future.error(const CollaborationIssue('disconnected'));
    }
    final id = viewer;
    setState(() => ++_manualQualityRequests);
    final task = _session.quality.run(() async {
      final backend = collaboration;
      if (!mounted || viewer != id || !displayAvailable || backend == null) {
        throw const CollaborationIssue('disconnected');
      }
      // A launch/default request already sent to the host must finish before a manual change.
      final pending = _defaultRequest;
      _resetQualityDefaults(confirmed: true);
      final epoch = _session.quality.revision;
      if (pending != null) {
        try {
          final applied = await pending;
          if (mounted && viewer == id && epoch == _session.quality.revision) {
            setState(() => _applied = applied);
          }
        } on CollaborationIssue {
          // The explicit request still gets its own attempt.
        }
      }
      if (!mounted ||
          epoch != _session.quality.revision ||
          viewer != id ||
          !displayAvailable) {
        throw const CollaborationIssue('disconnected');
      }
      try {
        final applied = await backend.setQuality(id, quality);
        if (!mounted || epoch != _session.quality.revision || viewer != id) {
          throw const CollaborationIssue('disconnected');
        }
        setState(() {
          _videoQuality = quality;
          _applied = applied;
        });
        _rememberSession();
        return applied;
      } on CollaborationIssue {
        if (mounted && epoch == _session.quality.revision && _applied == null) {
          _resetQualityDefaults();
        }
        rethrow;
      }
    });
    return task.whenComplete(() {
      if (mounted) setState(() => --_manualQualityRequests);
    });
  }

  String get _currentStatus => switch (_frames.status) {
    2 when _info.mediaInterrupted => mediaRecoveryNotice,
    2 when _switching => '正在切换显示器…',
    2 when _info.notice == 'display_changed' => '显示器发生变化，已切换到可用来源',
    2 when _info.notice == 'capture_unavailable' => '无法切换到该显示器',
    2 when _info.notice == 'input_unavailable' => '系统拒绝了键鼠权限，当前仅观看',
    2 when _info.canInput && _controlPaused => '已连接 · 控制已暂停',
    2 => _info.canInput ? '已连接 · 可控制' : '已连接 · 仅观看',
    _ => sessionProgress(_frames.status),
  };

  Widget _login() => Center(
    child: Padding(
      padding: const EdgeInsets.all(NdSpace.xxl),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(_targetLabel, style: Theme.of(context).textTheme.titleLarge),
          const SizedBox(height: NdSpace.md),
          if (_issue case final issue?) ...[
            Semantics(
              liveRegion: true,
              child: Text(issue, textAlign: TextAlign.center),
            ),
            const SizedBox(height: NdSpace.lg),
          ],
          OverflowBar(
            alignment: MainAxisAlignment.center,
            spacing: NdSpace.sm,
            overflowSpacing: 6,
            children: [
              NdButton(
                variant: NdButtonVariant.ghost,
                onPressed: _confirmClose,
                child: const Text('关闭窗口'),
              ),
              NdButton(
                variant: NdButtonVariant.accent,
                onPressed: _reconnect,
                child: const Text('重新连接'),
              ),
            ],
          ),
        ],
      ),
    ),
  );
}
