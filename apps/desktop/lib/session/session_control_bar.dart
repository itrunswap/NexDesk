import 'package:flutter/material.dart';

import '../lan/native_collaboration.dart';
import '../lan/session_tools.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'cascading_menu.dart';
import 'session_display_controller.dart';
import 'session_display_modes.dart';
import 'session_volume_menu.dart';

const windowsSecurityKeys = [0x000700e0, 0x000700e2, 0x0007004c];

class SessionControlBar extends StatelessWidget {
  const SessionControlBar({
    super.key,
    required this.session,
    required this.modes,
    required this.label,
    required this.displayActions,
    required this.paused,
    required this.fullscreen,
    required this.onMenuChanged,
    required this.onToggleControl,
    required this.onKeys,
    required this.onFullscreen,
    required this.onEnd,
    this.onBack,
    this.onFiles,
    this.onPopOut,
    this.sync,
  });

  final SessionDisplayController session;
  final SessionDisplayModes modes;
  final String label;
  final List<Widget> displayActions;
  final bool paused, fullscreen;
  final ValueChanged<bool> onMenuChanged;
  final ValueChanged<List<int>> onKeys;
  final VoidCallback onToggleControl, onFullscreen;
  final VoidCallback? onEnd, onBack, onFiles, onPopOut;
  final Widget? sync;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final tools = SessionToolActions(context, session);
    final displays = session.info.displays;
    final available = session.displayAvailable;
    final previewing = modes.busy || modes.preview != null;
    final canInspect = available && session.collaboration != null;
    final canInput = session.canControl && !previewing;
    final clipboard =
        available && session.allows(CollaborationCapability.clipboard);
    final canSwitch =
        available &&
        !previewing &&
        !session.switchingDisplay &&
        displays.length > 1;
    final route = switch (session.info.route) {
      'relay' => '中继',
      'direct' => '直连',
      _ when session.ready && session.launch.origin == null => '局域网',
      _ when session.ready => '已连接',
      _ => '连接中',
    };
    return Material(
      color: p.bgSidebar,
      shape: Border(bottom: BorderSide(color: p.border)),
      child: SizedBox(
        height: 44,
        child: LayoutBuilder(
          builder: (context, constraints) => SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.symmetric(horizontal: NdSpace.sm),
            child: ConstrainedBox(
              constraints: BoxConstraints(
                minWidth: (constraints.maxWidth - 2 * NdSpace.sm).clamp(
                  0.0,
                  double.infinity,
                ),
              ),
              child: Row(
                spacing: NdSpace.md,
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Row(
                    spacing: NdSpace.sm,
                    children: [
                      if (onBack case final back?)
                        NdButton(
                          icon: Icons.arrow_back,
                          size: NdButtonSize.sm,
                          onPressed: back,
                          child: const Text('返回'),
                        ),
                      ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 156),
                        child: Tooltip(
                          message: label,
                          child: Text(
                            label,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: NdTextStyle.heading.copyWith(color: p.text),
                          ),
                        ),
                      ),
                      SizedBox(
                        width: 52,
                        child: Align(
                          alignment: Alignment.centerLeft,
                          child: NdBadge(route, tone: NdBadgeTone.blue),
                        ),
                      ),
                    ],
                  ),
                  Row(
                    spacing: NdSpace.xs,
                    children: [
                      ...displayActions,
                      Tooltip(
                        message: '连接与媒体统计',
                        child: SizedBox(
                          key: const ValueKey('session-media-button'),
                          width: 122,
                          child: NdButton(
                            onPressed: canInspect ? tools.diagnostics : null,
                            size: NdButtonSize.sm,
                            padding: const EdgeInsets.symmetric(horizontal: 6),
                            expand: true,
                            child: Row(
                              spacing: NdSpace.xs,
                              children: [
                                NdStatusDot(
                                  color: session.ready ? p.green : p.iconMuted,
                                ),
                                Expanded(
                                  child: FittedBox(
                                    fit: BoxFit.scaleDown,
                                    alignment: Alignment.centerRight,
                                    child: Text(
                                      session.timing,
                                      style: NdTextStyle.caption.merge(
                                        NdTextStyle.tnum,
                                      ),
                                      maxLines: 1,
                                    ),
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                      SessionVolumeMenu(
                        session: session,
                        onOpenChanged: onMenuChanged,
                      ),
                      NdMenu(
                        width: 200,
                        onOpenChanged: onMenuChanged,
                        anchor: (menu) => NdIconButton(
                          tooltip: '切换显示器',
                          icon: Icons.monitor_outlined,
                          size: NdButtonSize.sm,
                          onPressed: canSwitch ? menu.toggle : null,
                        ),
                        items: [
                          for (final display in displays)
                            NdMenuItem(
                              display.label,
                              selected: display.id == session.info.selected,
                              onPressed: canSwitch
                                  ? () => session.selectDisplay(display.id)
                                  : null,
                            ),
                        ],
                      ),
                      NdIconButton(
                        tooltip: '远程终端',
                        icon: Icons.terminal,
                        size: NdButtonSize.sm,
                        onPressed: tools.hasTerminal ? tools.terminal : null,
                      ),
                      NdIconButton(
                        tooltip: !session.info.canInput && canInspect
                            ? '申请控制'
                            : paused
                            ? '恢复控制'
                            : '仅观看',
                        icon: paused || !session.info.canInput
                            ? Icons.visibility_outlined
                            : Icons.mouse_outlined,
                        size: NdButtonSize.sm,
                        active: paused,
                        onPressed: available && session.info.canInput
                            ? onToggleControl
                            : canInspect
                            ? tools.requestControl
                            : null,
                      ),
                      NdMenu(
                        width: 200,
                        onOpenChanged: onMenuChanged,
                        anchor: (menu) => NdIconButton(
                          tooltip: '更多工具',
                          icon: Icons.more_horiz,
                          size: NdButtonSize.sm,
                          onPressed: canInspect ? menu.toggle : null,
                        ),
                        items: [
                          NdMenuItem(
                            '发送文本',
                            icon: Icons.notes,
                            onPressed: canInput && tools.canType
                                ? tools.text
                                : null,
                          ),
                          NdSubmenu('同步剪贴板', [
                            NdMenuItem(
                              '发送本机剪贴板文本',
                              onPressed: clipboard
                                  ? () => tools.clipboard(send: true)
                                  : null,
                            ),
                            NdMenuItem(
                              '取回远端剪贴板文本',
                              onPressed: clipboard
                                  ? () => tools.clipboard(send: false)
                                  : null,
                            ),
                          ], icon: Icons.content_paste),
                          NdMenuItem(
                            '发送 Ctrl + Alt + Del',
                            icon: Icons.keyboard_command_key,
                            hint: '发送普通组合键，受被控系统安全桌面限制',
                            onPressed: canInput
                                ? () => onKeys(windowsSecurityKeys)
                                : null,
                          ),
                          menuDivider,
                          NdMenuItem(
                            '连接与媒体统计',
                            icon: Icons.monitor_heart_outlined,
                            onPressed: canInspect ? tools.diagnostics : null,
                          ),
                        ],
                      ),
                    ],
                  ),
                  Row(
                    spacing: NdSpace.xs,
                    children: [
                      ?sync,
                      NdButton(
                        icon: Icons.folder_outlined,
                        size: NdButtonSize.sm,
                        onPressed: tools.hasFiles
                            ? onFiles ?? tools.files
                            : null,
                        child: const Text('传文件'),
                      ),
                      NdIconButton(
                        tooltip: fullscreen ? '退出全屏' : '全屏',
                        icon: fullscreen
                            ? Icons.fullscreen_exit
                            : Icons.fullscreen,
                        size: NdButtonSize.sm,
                        onPressed: onFullscreen,
                      ),
                      if (onBack != null)
                        NdIconButton(
                          tooltip: '弹出独立窗口',
                          icon: Icons.open_in_new,
                          size: NdButtonSize.sm,
                          onPressed: available && !previewing ? onPopOut : null,
                        ),
                      NdIconButton(
                        tooltip: '断开连接',
                        icon: Icons.link_off,
                        variant: NdButtonVariant.danger,
                        size: NdButtonSize.sm,
                        onPressed: onEnd,
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

Future<bool?> confirmSessionEnd(BuildContext context, String label) =>
    NdModal.show<bool>(
      context,
      builder: (context) => NdModal(
        title: '断开远程连接？',
        actions: [
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => Navigator.pop(context, false),
            child: const Text('继续会话'),
          ),
          NdButton(
            variant: NdButtonVariant.danger,
            onPressed: () => Navigator.pop(context, true),
            child: const Text('断开连接'),
          ),
        ],
        child: Text('将结束与 $label 的当前会话。'),
      ),
    );
