import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../lan/native_desktop.dart';
import '../lan/remote_surface.dart';
import '../lan/session_status.dart';
import '../session/session_control_bar.dart';
import '../session/display_preview_bar.dart';
import '../session/session_display_menu.dart';
import '../session/session_media_status.dart';
import '../settings/workspace_preferences.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'sync_popover.dart';
import 'wall_controller.dart';
import 'wall_session.dart';
import 'wall_session_actions.dart';

class FocusSessionView extends StatefulWidget {
  const FocusSessionView({
    super.key,
    required this.wall,
    required this.session,
    this.onTransfer,
  });
  final WallController wall;
  final WallSession session;
  final VoidCallback? onTransfer;

  @override
  State<FocusSessionView> createState() => _FocusSessionViewState();
}

class _FocusSessionViewState extends State<FocusSessionView> {
  final _focus = FocusNode(debugLabel: 'focused remote desktop');
  late final _modes = session.displayModes;
  late final _updates = Listenable.merge([session, _modes]);
  final _shortcuts = <PhysicalKeyboardKey>{};
  WallSession get session => widget.session;
  String? _checkedDisplay;
  bool _menuOpen = false;
  bool _fullscreen = false, _switchingWindowMode = false;

  @override
  void initState() {
    super.initState();
    _focus.addListener(_surfaceFocusChanged);
    _focus.requestFocus();
    _updates.addListener(_refreshLocalMode);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      _refreshLocalMode();
      if (session.fullscreen) unawaited(_fullScreen(true, remember: false));
    });
  }

  void _refreshLocalMode() {
    final display = session.info.selected;
    if (!_modes.supported ||
        _modes.busy ||
        _modes.preview != null ||
        _checkedDisplay == display) {
      return;
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted ||
          !_modes.supported ||
          _modes.busy ||
          _modes.preview != null ||
          _checkedDisplay == session.info.selected) {
        return;
      }
      _checkedDisplay = session.info.selected;
      unawaited(_modes.load(autoMatch: View.of(context).display.size));
    });
  }

  void _surfaceFocusChanged() {
    if (!_focus.hasFocus) _shortcuts.clear();
  }

  void _release() {
    _shortcuts.clear();
    widget.wall.sendInput(session.viewer, DesktopAction.release);
  }

  void _menuVisibilityChanged(bool open) {
    _release();
    if (mounted) setState(() => _menuOpen = open);
  }

  void _back() {
    _release();
    widget.wall.back();
  }

  Future<void> _fullScreen(bool value, {bool remember = true}) async {
    if (_switchingWindowMode) return;
    _switchingWindowMode = true;
    _release();
    final renderer = session.native.preview;
    try {
      await renderer.setFullscreen(value);
      if (mounted) {
        setState(() => _fullscreen = value);
        if (remember) {
          session.fullscreen = value;
          session.remember();
        }
      } else if (value) {
        await renderer.setFullscreen(false);
      }
    } on PlatformException {
      if (mounted) _notice('无法切换全屏。');
    } on MissingPluginException {
      if (mounted) _notice('当前构建缺少全屏支持。');
    } finally {
      _switchingWindowMode = false;
    }
  }

  void _notice(String issue) => NdToastOverlay.show(context, issue);

  bool _shortcut(KeyEvent event) {
    if (_menuOpen) return false;
    if (event is KeyUpEvent) return _shortcuts.remove(event.physicalKey);
    if (event is! KeyDownEvent) return _shortcuts.contains(event.physicalKey);
    // A key released while another view had focus can arrive as a fresh down.
    _shortcuts.remove(event.physicalKey);
    final modifiers = SessionHotkey.activeModifiers();
    for (final action in const [
      SessionShortcut.wall,
      SessionShortcut.fullscreen,
      SessionShortcut.windowsSecurity,
      SessionShortcut.nextDisplay,
      SessionShortcut.synchronize,
    ]) {
      final binding = session.preferences.shortcut(action);
      if (binding.modifiers != modifiers ||
          binding.key != event.logicalKey.keyId) {
        continue;
      }
      widget.wall.sendInput(session.viewer, DesktopAction.release);
      switch (action) {
        case SessionShortcut.wall:
          _back();
        case SessionShortcut.fullscreen:
          unawaited(_fullScreen(!_fullscreen));
        case SessionShortcut.windowsSecurity:
          _sendKeys(windowsSecurityKeys);
        case SessionShortcut.nextDisplay:
          final displays = session.info.displays;
          if (displays.length > 1 && _modes.preview == null && !_modes.busy) {
            final index = displays.indexWhere(
              (item) => item.id == session.info.selected,
            );
            session.selectDisplay(displays[(index + 1) % displays.length].id);
          }
        case SessionShortcut.synchronize:
          widget.wall.setSyncEnabled(!widget.wall.syncEnabled);
      }
      _shortcuts.add(event.physicalKey);
      return true;
    }
    return false;
  }

  void _sendKeys(List<int> keys) {
    if (!session.canControl || _modes.busy || _modes.preview != null) return;
    void send(int key, bool down) => widget.wall.sendInput(
      session.viewer,
      DesktopAction.key,
      generation: session.info.generation,
      code: key,
      down: down,
    );
    for (final key in keys) {
      send(key, true);
    }
    for (final key in keys.reversed) {
      send(key, false);
    }
  }

  Future<void> _disconnect() async {
    _release();
    final confirmed = await confirmSessionEnd(context, session.label);
    if (mounted && confirmed == true) await widget.wall.disconnect(session);
  }

  @override
  void dispose() {
    _updates.removeListener(_refreshLocalMode);
    _focus.removeListener(_surfaceFocusChanged);
    _shortcuts.clear();
    widget.wall.sendInput(session.viewer, DesktopAction.release);
    _modes.leaveView();
    if (_fullscreen) {
      unawaited(
        session.native.preview.setFullscreen(false).catchError((Object _) {}),
      );
    }
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _updates,
    builder: (context, _) => Focus(
      autofocus: true,
      skipTraversal: true,
      onFocusChange: (focused) {
        if (!focused) _shortcuts.clear();
      },
      onKeyEvent: (_, event) =>
          _shortcut(event) ? KeyEventResult.handled : KeyEventResult.ignored,
      child: FocusTraversalGroup(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            SessionDisplayMenu(
              session: session,
              modes: _modes,
              onOpenChanged: _menuVisibilityChanged,
              layout: (context, actions, _) => SessionControlBar(
                session: session,
                modes: _modes,
                label: session.label,
                displayActions: actions,
                paused: session.controlPaused,
                fullscreen: _fullscreen,
                onMenuChanged: _menuVisibilityChanged,
                onToggleControl: () {
                  _release();
                  session.toggleControl();
                },
                onKeys: _sendKeys,
                onFullscreen: () => _fullScreen(!_fullscreen),
                onBack: _back,
                onEnd: session.handoff ? null : _disconnect,
                sync: SyncPopover(
                  wall: widget.wall,
                  onOpenChanged: _menuVisibilityChanged,
                ),
                onFiles: () {
                  _release();
                  if (widget.onTransfer case final transfer?) {
                    transfer();
                  } else {
                    showWallFiles(context, session);
                  }
                },
                onPopOut: () {
                  _release();
                  popOutWallSession(context, widget.wall, session);
                },
              ),
            ),
            if (_modes.preview != null) DisplayPreviewBar(_modes),
            Expanded(
              child: ClipRect(
                child: ColoredBox(
                  color: NexDeskPalette.videoBackdrop,
                  child: _canvas(),
                ),
              ),
            ),
          ],
        ),
      ),
    ),
  );

  Widget _canvas() {
    final frames = session.frames;
    final texture = session.texture;
    final issue = session.textureIssue;
    if (!session.ready || texture == null || frames.width == 0) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              issue ??
                  (session.ready
                      ? '正在载入远程画面…'
                      : sessionProgress(frames.status)),
              style: const TextStyle(color: NexDeskPalette.glassText),
            ),
            if (issue != null)
              NdButton(
                onPressed: session.retryTexture,
                child: const Text('重新加载画面'),
              ),
          ],
        ),
      );
    }
    final preferences = session.preferences;
    return Stack(
      fit: StackFit.expand,
      children: [
        RemoteSurface(
          send: widget.wall.sendInput,
          cursorChanges: session.native.cursorChanges,
          viewer: session.viewer,
          texture: texture,
          focus: _focus,
          frameWidth: frames.width,
          frameHeight: frames.height,
          generation: session.info.generation,
          canInput:
              !_menuOpen &&
              session.canControl &&
              !_modes.busy &&
              _modes.preview == null,
          scale: session.scale,
          measurements: session.measurements,
          zoomPercent: session.zoomPercent,
          liftShadows: session.liftShadows,
          wheelSpeed: preferences.wheelSpeed,
          invertWheel: preferences.enabled('invert_wheel'),
          swapButtons: preferences.enabled('swap_buttons'),
          forwardShortcuts: preferences.enabled(
            'forward_shortcuts',
            defaultValue: true,
          ),
          onShortcut: _shortcut,
        ),
        if (session.showMediaStatus)
          Positioned(
            left: NdSpace.md,
            right: NdSpace.md,
            bottom: NdSpace.md,
            child: IgnorePointer(
              child: Center(child: SessionMediaStatus(session: session)),
            ),
          ),
        Positioned(
          top: NdSpace.md,
          left: NdSpace.sm,
          right: NdSpace.sm,
          child: IgnorePointer(
            child: Center(
              child: _FocusStatus(
                session.info.mediaInterrupted
                    ? mediaRecoveryNotice
                    : '${session.canControl ? '可控制' : '仅观看'} · ${frames.width} × ${frames.height} · ${session.preferredQuality.profile.label}',
                persistent: session.info.mediaInterrupted,
              ),
            ),
          ),
        ),
      ],
    );
  }
}

class _FocusStatus extends StatefulWidget {
  const _FocusStatus(this.label, {this.persistent = false});
  final String label;
  final bool persistent;

  @override
  State<_FocusStatus> createState() => _FocusStatusState();
}

class _FocusStatusState extends State<_FocusStatus> {
  Timer? _hide;

  @override
  void initState() {
    super.initState();
    _showBriefly();
  }

  @override
  void didUpdateWidget(_FocusStatus old) {
    super.didUpdateWidget(old);
    if (old.label != widget.label || old.persistent != widget.persistent) {
      _showBriefly();
    }
  }

  void _showBriefly() {
    _hide?.cancel();
    if (widget.persistent) {
      _hide = null;
      return;
    }
    _hide = Timer(
      const Duration(seconds: 3),
      () => setState(() => _hide = null),
    );
  }

  @override
  void dispose() {
    _hide?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => !widget.persistent && _hide == null
      ? const SizedBox.shrink()
      : NdGlassChip(label: widget.label, mono: true);
}
