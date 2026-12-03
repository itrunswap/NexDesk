import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../lan/native_desktop.dart';
import '../lan/remote_surface.dart';
import '../lan/session_status.dart';
import '../lan/session_tools.dart';
import '../session/cascading_menu.dart';
import '../session/display_preview_bar.dart';
import '../session/session_display_menu.dart';
import '../session/session_media_status.dart';
import '../settings/workspace_preferences.dart';
import '../ui/nexdesk_theme.dart';
import '../ui/workspace_widgets.dart';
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

  void _notice(String issue) =>
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(issue)));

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
          if (session.canControl && _modes.preview == null) {
            const keys = [0x000700e0, 0x000700e2, 0x0007004c];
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

  void _tools() {
    final backend = session.collaboration;
    if (backend == null) return;
    _release();
    unawaited(
      showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('会话工具'),
          content: SizedBox(
            width: 364,
            child: ListenableBuilder(
              listenable: _updates,
              builder: (context, _) =>
                  !mounted ||
                      !session.ready ||
                      session.handoff ||
                      session.inWindow
                  ? const Text('当前会话不可用。')
                  : SessionTools(
                      session: session,
                      canInput:
                          session.canControl &&
                          !_modes.busy &&
                          _modes.preview == null,
                    ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('关闭'),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _disconnect() async {
    _release();
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('断开远程连接？'),
        content: Text('将结束与 ${session.label} 的当前会话。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('继续会话'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('断开连接'),
          ),
        ],
      ),
    );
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
            _toolbar(context),
            if (_modes.preview != null) DisplayPreviewBar(_modes),
            Expanded(
              child: Padding(
                padding: const EdgeInsets.fromLTRB(26, 0, 26, 22),
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: Colors.black,
                    borderRadius: BorderRadius.circular(14),
                    border: Border.all(
                      color: NexDeskTokens.accentBorder,
                      width: 2,
                    ),
                  ),
                  child: Padding(
                    padding: const EdgeInsets.all(2),
                    child: ClipRRect(
                      borderRadius: BorderRadius.circular(12),
                      child: _canvas(),
                    ),
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    ),
  );

  Widget _toolbar(BuildContext context) {
    final disabled = !session.ready || session.handoff;
    final modesBusy = _modes.busy || _modes.preview != null;
    final canSwitchDisplay =
        !disabled &&
        !modesBusy &&
        !session.switchingDisplay &&
        session.info.displays.length > 1;
    return Padding(
      padding: const EdgeInsets.fromLTRB(26, 20, 26, 14),
      child: Wrap(
        spacing: 8,
        runSpacing: 8,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          OutlinedButton.icon(
            onPressed: _back,
            icon: const Icon(Icons.arrow_back, size: 16),
            label: const Text('返回'),
          ),
          ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 185),
            child: Text(
              session.label,
              overflow: TextOverflow.ellipsis,
              style: Theme.of(context).textTheme.titleMedium,
            ),
          ),
          PillBadge(session.routeLabel),
          SessionDisplayMenu(
            session: session,
            modes: _modes,
            onOpenChanged: _menuVisibilityChanged,
          ),
          CascadingMenu(
            width: 206,
            onOpenChanged: _menuVisibilityChanged,
            anchor: (menu) => wallIconButton(
              label: '切换显示器',
              icon: Icons.monitor_outlined,
              onPressed: canSwitchDisplay
                  ? () => menu.isOpen ? menu.close() : menu.open()
                  : null,
            ),
            items: [
              for (final display in session.info.displays)
                CascadeItem(
                  display.label,
                  selected: display.id == session.info.selected,
                  onPressed: canSwitchDisplay
                      ? () => session.selectDisplay(display.id)
                      : null,
                ),
            ],
          ),
          wallIconButton(
            icon: session.controlPaused || !session.info.canInput
                ? Icons.visibility_outlined
                : Icons.mouse_outlined,
            label: session.controlPaused ? '恢复控制' : '仅观看',
            onPressed: !disabled && session.info.canInput
                ? () {
                    _release();
                    session.toggleControl();
                  }
                : null,
          ),
          wallIconButton(
            icon: Icons.more_horiz,
            label: '会话工具',
            onPressed: !disabled && session.grant != null ? _tools : null,
          ),
          SyncPopover(wall: widget.wall, onOpen: _release),
          OutlinedButton.icon(
            onPressed: !disabled && session.canSendFiles
                ? () {
                    _release();
                    if (widget.onTransfer case final transfer?) {
                      transfer();
                    } else {
                      showWallFiles(context, session);
                    }
                  }
                : null,
            icon: const Icon(Icons.upload_outlined, size: 16),
            label: const Text('传文件'),
          ),
          wallIconButton(
            icon: _fullscreen ? Icons.fullscreen_exit : Icons.fullscreen,
            label: _fullscreen ? '退出全屏' : '全屏',
            onPressed: () => _fullScreen(!_fullscreen),
          ),
          wallIconButton(
            icon: Icons.open_in_new,
            label: '弹出独立窗口',
            onPressed: !disabled && !modesBusy
                ? () {
                    _release();
                    popOutWallSession(context, widget.wall, session);
                  }
                : null,
          ),
          wallIconButton(
            icon: Icons.link_off,
            label: '断开连接',
            onPressed: session.handoff ? null : _disconnect,
          ),
          if (session.showMediaStatus && session.ready)
            SessionMediaStatus(session: session),
        ],
      ),
    );
  }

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
              style: const TextStyle(color: Colors.white),
            ),
            if (issue != null)
              FilledButton(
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
        Positioned(
          top: 12,
          left: 10,
          right: 10,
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
      : DecoratedBox(
          decoration: BoxDecoration(
            color: const Color(0xCC191612),
            borderRadius: BorderRadius.circular(100),
          ),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 6),
            child: Text(
              widget.label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(color: Colors.white, fontSize: 12),
            ),
          ),
        );
}
