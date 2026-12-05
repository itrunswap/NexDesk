import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../lan/native_collaboration.dart';
import '../lan/session_tools.dart';
import '../lan/session_window.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'session_display_modes.dart';
import 'cascading_menu.dart';
import 'session_display_controller.dart';
import 'session_control_bar.dart';

class FloatingControlMenu extends StatefulWidget {
  const FloatingControlMenu({
    super.key,
    required this.session,
    required this.modes,
    required this.surface,
    required this.displayBranch,
    required this.paused,
    required this.fullscreen,
    required this.onOpenChanged,
    required this.onToggleControl,
    required this.onFullscreen,
    required this.onKeys,
    required this.onEnd,
  });
  final SessionDisplayController session;
  final SessionDisplayModes modes;
  final Widget surface, displayBranch;
  final bool paused, fullscreen;
  final ValueChanged<bool> onOpenChanged;
  final VoidCallback onToggleControl, onFullscreen, onEnd;
  final ValueChanged<List<int>> onKeys;
  @override
  State<FloatingControlMenu> createState() => _FloatingControlMenuState();
}

class _FloatingControlMenuState extends State<FloatingControlMenu> {
  final _root = NdMenuController();
  Offset _position = const Offset(NdSpace.md, NdSpace.md);
  static const _size = 28.0;
  static const _menuGap = NdSpace.sm;
  SessionDisplayController get session => widget.session;

  Offset _clamp(Offset value, Size size) => Offset(
    value.dx.clamp(0, math.max(0.0, size.width - _size)).toDouble(),
    value.dy.clamp(0, math.max(0.0, size.height - _size)).toDouble(),
  );

  void _notice(String text) {
    if (mounted) {
      NdToastOverlay.show(context, text);
    }
  }

  Future<void> _copyInfo() async {
    final id = session.launch.address;
    final masked =
        session.launch.origin != null && RegExp(r'^\d{9}$').hasMatch(id)
        ? '${id.substring(0, 3)} *** ${id.substring(6)}'
        : '局域网设备（地址已隐藏）';
    try {
      await Clipboard.setData(
        ClipboardData(text: '$masked · ${session.receivedSummary}'),
      );
      _notice('已复制脱敏设备信息。');
    } on PlatformException {
      _notice('系统无法访问剪贴板。');
    }
  }

  Widget _quick(IconData icon, String name, VoidCallback? action) =>
      NdIconButton(
        tooltip: name,
        size: NdButtonSize.sm,
        icon: icon,
        onPressed: action == null
            ? null
            : () {
                _root.close();
                action();
              },
      );

  List<Widget> _items() {
    final tools = SessionToolActions(context, session);
    final displays = session.info.displays;
    final index = displays.indexWhere((d) => d.id == session.info.selected);
    final canSwitch =
        session.displayAvailable &&
        !session.switchingDisplay &&
        !widget.modes.busy &&
        widget.modes.preview == null;
    final canInput =
        session.canControl &&
        !widget.modes.busy &&
        widget.modes.preview == null;
    final clipboard = session.allows(CollaborationCapability.clipboard);
    return [
      Row(
        mainAxisAlignment: MainAxisAlignment.spaceBetween,
        children: [
          _quick(
            Icons.monitor_outlined,
            '切换显示器 · ${index < 0 ? '—' : index + 1}/${displays.length}',
            displays.length > 1 && canSwitch
                ? () => session.selectDisplay(
                    displays[(index + 1) % displays.length].id,
                  )
                : null,
          ),
          _quick(
            session.volume == 0
                ? Icons.volume_off_outlined
                : Icons.volume_up_outlined,
            '音量与静音',
            session.allows(CollaborationCapability.audio) ? tools.audio : null,
          ),
          _quick(Icons.remove, '最小化窗口', () async {
            if (!await SessionWindow.minimize()) _notice('无法最小化此窗口。');
          }),
          _quick(
            widget.fullscreen ? Icons.fullscreen_exit : Icons.fullscreen,
            widget.fullscreen ? '退出全屏' : '切换全屏',
            widget.onFullscreen,
          ),
        ],
      ),
      menuDivider,
      NdSubmenu('控制', [
        NdMenuItem(
          widget.paused ? '恢复控制' : '切换为只读',
          onPressed: session.displayAvailable && session.info.canInput
              ? widget.onToggleControl
              : null,
        ),
        if (!session.info.canInput)
          NdMenuItem(
            '申请控制',
            onPressed: session.displayAvailable && session.collaboration != null
                ? tools.requestControl
                : null,
          ),
        for (final (label, keys) in const [
          ('发送 Ctrl + Alt + Del', windowsSecurityKeys),
          ('Alt + Tab', [0x000700e2, 0x0007002b]),
          ('Ctrl + Esc', [0x000700e0, 0x00070029]),
          ('Command / Win + Tab', [0x000700e3, 0x0007002b]),
        ])
          NdMenuItem(
            label,
            onPressed: canInput ? () => widget.onKeys(keys) : null,
            hint: label == '发送 Ctrl + Alt + Del' ? '发送普通组合键，受被控系统安全桌面限制' : null,
          ),
        NdMenuItem(
          '输入文本',
          onPressed: canInput && tools.canType ? tools.text : null,
        ),
        NdSubmenu('同步剪贴板', [
          NdMenuItem(
            '发送本机剪贴板文本',
            onPressed: clipboard ? () => tools.clipboard(send: true) : null,
          ),
          NdMenuItem(
            '取回远端剪贴板文本',
            onPressed: clipboard ? () => tools.clipboard(send: false) : null,
          ),
        ]),
      ], icon: Icons.mouse_outlined),
      widget.displayBranch,
      NdMenuItem(
        '远程终端',
        icon: Icons.terminal,
        onPressed: tools.hasTerminal ? tools.terminal : null,
      ),
      NdMenuItem(
        '文件传输',
        icon: Icons.folder_outlined,
        onPressed: tools.hasFiles ? tools.files : null,
      ),
      NdMenuItem(
        '复制被控信息',
        icon: Icons.copy_outlined,
        onPressed: session.ready ? _copyInfo : null,
      ),
      NdMenuItem(
        '连接与媒体统计',
        icon: Icons.monitor_heart_outlined,
        onPressed: session.displayAvailable && session.collaboration != null
            ? tools.diagnostics
            : null,
      ),
      menuDivider,
      NdMenuItem(
        '结束远控',
        icon: Icons.power_settings_new,
        danger: true,
        onPressed: widget.onEnd,
      ),
      NdSubmenu('阶段 2', const [
        NdMenuItem('被控本地外放', icon: Icons.volume_up_outlined),
        NdMenuItem('隐私屏 & 虚拟屏', icon: Icons.visibility_off_outlined),
      ]),
    ];
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, layout) {
      final size = layout.biggest;
      final offset = _clamp(_position, size);
      return Stack(
        fit: StackFit.expand,
        children: [
          widget.surface,
          Positioned(
            left: offset.dx,
            top: offset.dy,
            child: NdMenu(
              controller: _root,
              alignmentOffset: const Offset(0, _menuGap),
              onOpenChanged: widget.onOpenChanged,
              items: _items(),
              anchor: (menu) => GestureDetector(
                onPanStart: (_) {
                  _position = offset;
                  if (menu.isOpen) menu.close();
                },
                onPanUpdate: (e) => setState(
                  () => _position = _clamp(_position + e.delta, size),
                ),
                child: NdGlassChip(
                  label: '独立窗口悬浮控制菜单',
                  icon: Icons.tune,
                  iconOnly: true,
                  onPressed: () => menu.toggle(),
                ),
              ),
            ),
          ),
        ],
      );
    },
  );
}
