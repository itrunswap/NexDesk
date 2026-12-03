import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../lan/native_collaboration.dart';
import '../lan/session_tools.dart';
import '../lan/session_window.dart';
import 'session_display_modes.dart';
import 'cascading_menu.dart';
import 'session_display_controller.dart';
import 'session_display_menu.dart';

class FloatingControlMenu extends StatefulWidget {
  const FloatingControlMenu({
    super.key,
    required this.session,
    required this.modes,
    required this.surface,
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
  final Widget surface;
  final bool paused, fullscreen;
  final ValueChanged<bool> onOpenChanged;
  final VoidCallback onToggleControl, onFullscreen, onEnd;
  final ValueChanged<List<int>> onKeys;
  @override
  State<FloatingControlMenu> createState() => _FloatingControlMenuState();
}

class _FloatingControlMenuState extends State<FloatingControlMenu> {
  final _root = MenuController();
  Offset _position = const Offset(14, 14);
  static const _size = 40.0;
  static const _menuGap = 6.0;
  SessionDisplayController get session => widget.session;

  Offset _clamp(Offset value, Size size) => Offset(
    value.dx.clamp(0, math.max(0.0, size.width - _size)).toDouble(),
    value.dy.clamp(0, math.max(0.0, size.height - _size)).toDouble(),
  );

  void _notice(String text) {
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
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

  Widget _quick(IconData icon, String name, VoidCallback? action) => IconButton(
    tooltip: name,
    iconSize: 18,
    visualDensity: VisualDensity.compact,
    icon: Icon(icon),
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
      MenuBranch('控制', [
        CascadeItem(
          widget.paused ? '恢复控制' : '切换为只读',
          onPressed: session.displayAvailable && session.info.canInput
              ? widget.onToggleControl
              : null,
        ),
        if (!session.info.canInput)
          CascadeItem(
            '申请控制',
            onPressed: session.displayAvailable && session.collaboration != null
                ? tools.requestControl
                : null,
          ),
        for (final (label, keys) in const [
          ('发送 Ctrl + Alt + Del', [0x000700e0, 0x000700e2, 0x0007004c]),
          ('Alt + Tab', [0x000700e2, 0x0007002b]),
          ('Ctrl + Esc', [0x000700e0, 0x00070029]),
          ('Command / Win + Tab', [0x000700e3, 0x0007002b]),
        ])
          CascadeItem(
            label,
            onPressed: canInput ? () => widget.onKeys(keys) : null,
            hint: label == '发送 Ctrl + Alt + Del' ? '发送普通组合键，受被控系统安全桌面限制' : null,
          ),
        CascadeItem(
          '输入文本',
          onPressed: canInput && tools.canType ? tools.text : null,
        ),
        MenuBranch('同步剪贴板', [
          CascadeItem(
            '发送本机剪贴板文本',
            onPressed: clipboard ? () => tools.clipboard(send: true) : null,
          ),
          CascadeItem(
            '取回远端剪贴板文本',
            onPressed: clipboard ? () => tools.clipboard(send: false) : null,
          ),
        ]),
      ], icon: Icons.mouse_outlined),
      SessionDisplayMenu(
        session: session,
        modes: widget.modes,
        independentWindow: true,
      ),
      CascadeItem(
        '文件传输',
        icon: Icons.folder_outlined,
        onPressed: tools.hasFiles ? tools.files : null,
      ),
      CascadeItem(
        '复制被控信息',
        icon: Icons.copy_outlined,
        onPressed: session.ready ? _copyInfo : null,
      ),
      MenuBranch('会话工具', [
        CascadeItem(
          '连接与媒体统计',
          onPressed: session.ready && session.collaboration != null
              ? tools.diagnostics
              : null,
        ),
      ], icon: Icons.monitor_heart_outlined),
      menuDivider,
      CascadeItem(
        '结束远控',
        icon: Icons.power_settings_new,
        danger: true,
        onPressed: widget.onEnd,
      ),
      MenuBranch('阶段 2', const [
        CascadeItem('被控本地外放', icon: Icons.volume_up_outlined),
        CascadeItem('隐私屏 & 虚拟屏', icon: Icons.visibility_off_outlined),
      ]),
    ];
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, layout) {
      final size = layout.biggest;
      final offset = _clamp(_position, size);
      final room = math.max(offset.dy, size.height - offset.dy - _size);
      return Stack(
        fit: StackFit.expand,
        children: [
          widget.surface,
          Positioned(
            left: offset.dx,
            top: offset.dy,
            child: CascadingMenu(
              controller: _root,
              width: 242,
              maxHeight: math.max(1.0, room - _menuGap),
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
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    gradient: const LinearGradient(
                      colors: [Color(0xFFBA7B1D), Color(0xFF84500B)],
                    ),
                    border: Border.all(
                      color: Colors.white.withValues(alpha: .88),
                      width: 2,
                    ),
                    boxShadow: const [
                      BoxShadow(
                        color: Color(0x48241A0A),
                        blurRadius: 12,
                        offset: Offset(0, 4),
                      ),
                    ],
                  ),
                  child: SizedBox.square(
                    dimension: _size,
                    child: IconButton(
                      tooltip: '独立窗口悬浮控制菜单',
                      padding: EdgeInsets.zero,
                      onPressed: () => menu.isOpen ? menu.close() : menu.open(),
                      icon: const Text(
                        'N',
                        style: TextStyle(
                          color: Colors.white,
                          fontSize: 16,
                          fontWeight: FontWeight.w800,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ],
      );
    },
  );
}
