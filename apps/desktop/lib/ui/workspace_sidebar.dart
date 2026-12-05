import 'package:flutter/material.dart';

import '../connection/device_id.dart';
import 'components/nd_components.dart';
import 'brand.dart';
import 'theme/nd_theme.dart';

enum WorkspaceDestination {
  wall('屏幕墙', Icons.grid_view_outlined, NdGlyph.wall),
  devices('设备', Icons.desktop_windows_outlined, NdGlyph.desktop),
  assist('远程协助', Icons.link, NdGlyph.link),
  transfer('文件传输', Icons.swap_vert, NdGlyph.transfer),
  settings('设置', Icons.settings_outlined, NdGlyph.settings),
  feedback('诊断与反馈', Icons.chat_bubble_outline, NdGlyph.feedback);

  const WorkspaceDestination(this.label, this.icon, this.glyph);
  final String label;
  final IconData icon;
  final NdGlyph glyph;
}

class WorkspaceSidebar extends StatelessWidget {
  static const wideWidth = 224.0;
  static const compactWidth = 64.0;

  const WorkspaceSidebar({
    super.key,
    required this.destination,
    required this.onSelect,
    required this.onCommands,
    required this.compact,
    required this.online,
    required this.status,
    required this.sessions,
    required this.onlineDevices,
    required this.transfers,
    required this.receiverEnabled,
    required this.onReceiverChanged,
    this.identity,
    this.version,
  });

  final WorkspaceDestination destination;
  final ValueChanged<WorkspaceDestination> onSelect;
  final VoidCallback onCommands;
  final bool compact, online, receiverEnabled;
  final String status;
  final int sessions, onlineDevices, transfers;
  final String? identity, version;
  final ValueChanged<bool>? onReceiverChanged;

  static String commandKey(TargetPlatform platform) =>
      platform == TargetPlatform.macOS ? '⌘K' : 'Ctrl+K';

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final shortcut = commandKey(Theme.of(context).platform);
    final receiverLabel = identity;
    return Container(
      width: compact ? compactWidth : wideWidth,
      padding: const EdgeInsets.all(NdSpace.sm),
      decoration: BoxDecoration(
        color: p.bgSidebar,
        border: Border(right: BorderSide(color: p.border)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: EdgeInsets.all(compact ? NdSpace.xs : NdSpace.sm),
            child: Row(
              spacing: NdSpace.sm,
              children: [
                const TwinsillMark(),
                if (!compact) ...[
                  Expanded(
                    child: Text(
                      twinsillDisplayName,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: NdTextStyle.heading.copyWith(color: p.text),
                    ),
                  ),
                  if (version case final version?)
                    Flexible(
                      child: NdBadge(
                        version.startsWith('v') ? version : 'v$version',
                        mono: true,
                      ),
                    ),
                ],
              ],
            ),
          ),
          const SizedBox(height: NdSpace.xs),
          if (compact)
            Center(
              child: NdIconButton(
                key: const ValueKey('workspace-commands'),
                glyph: NdGlyph.search,
                variant: NdButtonVariant.subtle,
                tooltip: '搜索与命令（$shortcut）',
                onPressed: onCommands,
              ),
            )
          else
            NdButton(
              key: const ValueKey('workspace-commands'),
              variant: NdButtonVariant.subtle,
              glyph: NdGlyph.search,
              expand: true,
              onPressed: onCommands,
              trailing: NdBadge(shortcut),
              child: const Text('搜索与命令'),
            ),
          const SizedBox(height: NdSpace.md),
          Expanded(
            child: ListView(
              padding: EdgeInsets.zero,
              children: [
                _group(context, '工作台', const [
                  WorkspaceDestination.wall,
                  WorkspaceDestination.devices,
                  WorkspaceDestination.assist,
                  WorkspaceDestination.transfer,
                ]),
                const SizedBox(height: NdSpace.md),
                _group(context, '系统', const [
                  WorkspaceDestination.settings,
                  WorkspaceDestination.feedback,
                ]),
              ],
            ),
          ),
          const SizedBox(height: NdSpace.sm),
          const Divider(height: 1),
          Tooltip(
            message: status,
            child: Padding(
              padding: EdgeInsets.all(compact ? NdSpace.xs : NdSpace.sm),
              child: compact
                  ? Column(
                      mainAxisSize: MainAxisSize.min,
                      spacing: NdSpace.xs,
                      children: [
                        NdStatusDot(
                          color: online ? p.green : p.textMuted,
                          pulse: online,
                        ),
                        _receiverSwitch(),
                      ],
                    )
                  : Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      spacing: NdSpace.xs,
                      children: [
                        Row(
                          spacing: NdSpace.sm,
                          children: [
                            NdStatusDot(
                              color: online ? p.green : p.textMuted,
                              pulse: online,
                            ),
                            Expanded(
                              child: Text(
                                '本机可被控',
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: NdTextStyle.label.copyWith(
                                  color: p.text,
                                ),
                              ),
                            ),
                            _receiverSwitch(),
                          ],
                        ),
                        Text(
                          receiverLabel == null
                              ? status
                              : formatDeviceId(receiverLabel),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: NdTextStyle.caption
                              .merge(NdTextStyle.tnum)
                              .copyWith(color: p.textSecondary),
                        ),
                      ],
                    ),
            ),
          ),
        ],
      ),
    );
  }

  NdSwitch _receiverSwitch() => NdSwitch(
    key: const ValueKey('workspace-receiver'),
    value: receiverEnabled,
    label: '本机可被控',
    onChanged: onReceiverChanged,
  );

  Widget _group(
    BuildContext context,
    String heading,
    List<WorkspaceDestination> items,
  ) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    spacing: NdSpace.xs,
    children: [
      if (!compact)
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: NdSpace.sm),
          child: Text(
            heading,
            style: NdTextStyle.caption.copyWith(
              color: context.nd.textSecondary,
            ),
          ),
        ),
      for (final item in items) _navigation(item),
    ],
  );

  Widget _navigation(WorkspaceDestination item) {
    final active = item == destination;
    final count = switch (item) {
      WorkspaceDestination.wall => sessions,
      WorkspaceDestination.devices => onlineDevices,
      WorkspaceDestination.transfer => transfers,
      _ => null,
    };
    final childKey = ValueKey('workspace-nav-${item.name}');
    if (compact) {
      return Center(
        child: NdIconButton(
          key: childKey,
          glyph: item.glyph,
          variant: NdButtonVariant.navigation,
          tooltip: count == null || count == 0
              ? item.label
              : '${item.label} $count',
          active: active,
          onPressed: () => onSelect(item),
        ),
      );
    }
    return NdButton(
      key: childKey,
      variant: NdButtonVariant.navigation,
      glyph: item.glyph,
      expand: true,
      active: active,
      onPressed: () => onSelect(item),
      trailing: count == null || count == 0
          ? null
          : NdBadge('$count', mono: true),
      child: Text(item.label, overflow: TextOverflow.ellipsis),
    );
  }
}
