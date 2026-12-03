import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/video_quality.dart';
import '../preview/native_preview.dart';
import '../settings/workspace_preferences.dart';
import 'connection_password.dart';
import '../session/display_preview_bar.dart';
import '../session/floating_control_menu.dart';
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
  Timer? _poll;
  String? _issue;
  PreviewState _frames = const PreviewState();
  DesktopInfo _info = const DesktopInfo();
  late bool _canUseSaved = widget.launch.saved && _preferences.savePasswords;
  bool _askingPassword = false;
  bool _qualityDefaultsDone = false;
  int _qualityEpoch = 0, _qualityAttempts = 0;
  bool _qualityPending = false;
  Timer? _qualityRetry;
  Future<VideoQuality>? _defaultRequest;
  Future<void> _qualityTail = Future.value();
  int _manualQualityRequests = 0;
  @override
  bool get changingQuality => _manualQualityRequests != 0;
  VideoQuality? _applied;
  ToolbarState _toolbar = (grant: null, volume: 0);
  late SessionDisplayModes _modes;
  String? _checkedDisplay;
  bool _switching = false;
  Timer? _switchTimeout;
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
    _frames = const PreviewState(status: 1);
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
      _frames = const PreviewState(status: 1);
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
    _poll?.cancel();
    final interval = _videoVisible
        ? const Duration(milliseconds: 100)
        : const Duration(seconds: 1);
    _poll = Timer.periodic(interval, (_) => _refresh(id));
  }

  void _refresh(int id) {
    if (_viewer != id) return;
    final frames = widget.native.preview.inspect(id);
    if (frames.status == 11 && _frames.status != 11) {
      _resetQualityDefaults();
      _applied = null;
      _modes.leaveView();
      _checkedDisplay = null;
    }
    final info = widget.native.inspect(id);
    final error = sessionError(
      frames.status,
      byId: widget.launch.origin != null,
    );
    if (error != null) {
      if (frames.status == 14) _canUseSaved = false;
      _stop(error);
      return;
    }
    final toolbar = collaboration?.toolbarState(id) ?? (grant: null, volume: 0);
    if (frames.status == 2) {
      if (info.savedCredentials case final saved?) {
        _canUseSaved = saved && _preferences.savePasswords;
      }
      if (!_qualityDefaultsDone || !_volumeApplied) {
        _applySessionDefaults(id, toolbar);
      }
    }
    final displayChanged = _info.generation != info.generation;
    final reconnecting = frames.status == 11 && _frames.status != 11;
    if (displayChanged || _info.canInput && !info.canInput || reconnecting) {
      _release();
    }
    if (frames.status == _frames.status &&
        frames.width == _frames.width &&
        frames.height == _frames.height &&
        _info.matches(info) &&
        _toolbar == toolbar) {
      return;
    }
    setState(() {
      if (displayChanged || reconnecting) {
        _switching = false;
      }
      _frames = frames;
      _info = info;
      _toolbar = toolbar;
    });
    if (_modes.supported &&
        !_modes.busy &&
        _modes.preview == null &&
        _checkedDisplay != info.selected) {
      _checkedDisplay = info.selected;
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
        _qualityRetry != null ||
        _menuOpen) {
      return;
    }
    _qualityPending = true;
    final epoch = _qualityEpoch;
    final quality = _videoQuality;
    bool current() => _viewer == viewer && epoch == _qualityEpoch;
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
              ScaffoldMessenger.of(
                context,
              ).showSnackBar(const SnackBar(content: Text('被控端只应用了部分画质设置。')));
            }
          })
          .onError<CollaborationIssue>((error, _) {
            if (!mounted || !current()) return;
            if (error.transient && _qualityAttempts < 3) {
              final delay = Duration(seconds: 1 << _qualityAttempts++);
              _qualityRetry = Timer(delay, () => _qualityRetry = null);
              return;
            }
            _qualityDefaultsDone = true;
            ScaffoldMessenger.of(context).showSnackBar(
              SnackBar(content: Text('被控端未确认默认画质。${error.message}')),
            );
          })
          .whenComplete(() {
            if (identical(_defaultRequest, request)) _defaultRequest = null;
            if (mounted && current()) _qualityPending = false;
          }),
    );
  }

  void _resetQualityDefaults({bool confirmed = false}) {
    _qualityEpoch++;
    _qualityAttempts = 0;
    _qualityPending = false;
    _qualityDefaultsDone = confirmed;
    _qualityRetry?.cancel();
    _qualityRetry = null;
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
          ScaffoldMessenger.of(context)
              .showSnackBar(const SnackBar(content: Text('无法保存此设备的连接预设。')));
        }
      }
    });
  }

  void _release() {
    _localShortcuts.clear();
    if (_viewer case final viewer?) {
      widget.native.send(viewer, DesktopAction.release);
    }
  }

  void _stop([String? issue]) {
    _resetQualityDefaults();
    if (_viewer != null) {
      _modes.removeListener(_modesChanged);
      _modes.dispose();
    }
    _poll?.cancel();
    _switchTimeout?.cancel();
    _release();
    if (_full && !_closing) unawaited(_fullscreen(false));
    if (_viewer case final viewer? when _ownsViewer) {
      unawaited(widget.native.preview.stop(viewer));
    }
    setState(() {
      _viewer = null;
      _texture = null;
      _toolbar = (grant: null, volume: 0);
      _applied = null;
      _frames = const PreviewState();
      _info = const DesktopInfo();
      _issue = issue;
      _switching = false;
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
        final confirmed = await showDialog<bool>(
          context: context,
          builder: (context) => AlertDialog(
            title: const Text('断开远程连接？'),
            content: Text('将结束与 $_targetLabel 的当前会话。'),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context, false),
                child: const Text('继续会话'),
              ),
              FilledButton(
                onPressed: () => Navigator.pop(context, true),
                child: const Text('断开连接'),
              ),
            ],
          ),
        );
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
    final viewer = _viewer;
    if (display == null ||
        viewer == null ||
        display == _info.selected ||
        _switching ||
        _modes.preview != null ||
        _modes.busy) {
      return;
    }
    _release();
    if (widget.native.send(
      viewer,
      DesktopAction.select,
      generation: _info.generation,
      display: display,
    )) {
      setState(() => _switching = true);
      _switchTimeout?.cancel();
      _switchTimeout = Timer(const Duration(seconds: 3), () {
        if (mounted && _switching) setState(() => _switching = false);
      });
    }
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
        ScaffoldMessenger.of(context)
            .showSnackBar(const SnackBar(content: Text('无法切换全屏。')));
      }
    } on MissingPluginException {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(const SnackBar(content: Text('当前构建缺少全屏支持。')));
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
    _poll?.cancel();
    _switchTimeout?.cancel();
    _release();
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
                child: Column(
                  children: [
                    if (_modes.preview != null) DisplayPreviewBar(_modes),
                    Expanded(
                      child: FloatingControlMenu(
                        session: this,
                        modes: _modes,
                        paused: _controlPaused,
                        fullscreen: _full,
                        onOpenChanged: _setMenu,
                        onFullscreen: _toggleFullscreen,
                        onKeys: _shortcut,
                        onEnd: _confirmClose,
                        onToggleControl: () {
                          _release();
                          setState(() => _controlPaused = !_controlPaused);
                        },
                        surface: active && texture != null
                            ? _surface(viewer, texture)
                            : _waiting(viewer),
                      ),
                    ),
                  ],
                ),
              ),
      ),
    );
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
          _shortcut(const [0x000700e0, 0x000700e2, 0x0007004c]);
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
    final colors = Theme.of(context).colorScheme;
    return Stack(
      fit: StackFit.expand,
      children: [
        ColoredBox(
          color: Colors.black,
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
                child: Material(
                  color: colors.surface,
                  borderRadius: BorderRadius.circular(7),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 6,
                    ),
                    child: Semantics(
                      liveRegion: true,
                      child: Text(_currentStatus),
                    ),
                  ),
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
      padding: const EdgeInsets.all(24),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(_targetLabel, style: Theme.of(context).textTheme.titleLarge),
          const SizedBox(height: 12),
          Semantics(liveRegion: true, child: Text(_currentStatus)),
          const SizedBox(height: 12),
          if (_frames.status == 12) ...[
            const Text('请与被控端核对设备指纹。'),
            const SizedBox(height: 10),
            SelectableText(_info.identity ?? '', textAlign: TextAlign.center),
            const SizedBox(height: 12),
            FilledButton(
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
      setState(() => _volume = level);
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
    final task = _qualityTail.then((_) async {
      final backend = collaboration;
      if (!mounted || viewer != id || !displayAvailable || backend == null) {
        throw const CollaborationIssue('disconnected');
      }
      // A launch/default request already sent to the host must finish before a manual change.
      final pending = _defaultRequest;
      _resetQualityDefaults(confirmed: true);
      final epoch = _qualityEpoch;
      if (pending != null) {
        try {
          final applied = await pending;
          if (mounted && viewer == id && epoch == _qualityEpoch) {
            setState(() => _applied = applied);
          }
        } on CollaborationIssue {
          // The explicit request still gets its own attempt.
        }
      }
      if (!mounted ||
          epoch != _qualityEpoch ||
          viewer != id ||
          !displayAvailable) {
        throw const CollaborationIssue('disconnected');
      }
      try {
        final applied = await backend.setQuality(id, quality);
        if (!mounted || epoch != _qualityEpoch || viewer != id) {
          throw const CollaborationIssue('disconnected');
        }
        setState(() {
          _videoQuality = quality;
          _applied = applied;
        });
        _rememberSession();
        return applied;
      } on CollaborationIssue {
        if (mounted && epoch == _qualityEpoch && _applied == null) {
          _resetQualityDefaults();
        }
        rethrow;
      }
    });
    _qualityTail = task.then<void>(
      (_) {},
      onError: (Object _, StackTrace _) {},
    );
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
      padding: const EdgeInsets.all(24),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(_targetLabel, style: Theme.of(context).textTheme.titleLarge),
          const SizedBox(height: 12),
          if (_issue case final issue?) ...[
            Semantics(
              liveRegion: true,
              child: Text(issue, textAlign: TextAlign.center),
            ),
            const SizedBox(height: 16),
          ],
          OverflowBar(
            alignment: MainAxisAlignment.center,
            spacing: 8,
            overflowSpacing: 6,
            children: [
              TextButton(onPressed: _confirmClose, child: const Text('关闭窗口')),
              FilledButton(onPressed: _reconnect, child: const Text('重新连接')),
            ],
          ),
        ],
      ),
    ),
  );
}
