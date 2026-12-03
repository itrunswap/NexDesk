import 'package:flutter/material.dart';

import 'nexdesk_theme.dart';

enum WorkspaceDestination {
  wall('屏幕墙', Icons.grid_view_outlined),
  devices('设备', Icons.desktop_windows_outlined),
  assist('远程协助', Icons.link),
  transfer('传输', Icons.swap_vert),
  feedback('问题反馈', Icons.chat_bubble_outline),
  settings('设置', Icons.settings_outlined);

  const WorkspaceDestination(this.label, this.icon);
  final String label;
  final IconData icon;
}

class WorkspaceSidebar extends StatelessWidget {
  const WorkspaceSidebar({
    super.key,
    required this.destination,
    required this.onSelect,
    required this.compact,
    required this.online,
    required this.status,
    required this.sessions,
    required this.onlineDevices,
    this.version,
  });

  final WorkspaceDestination destination;
  final ValueChanged<WorkspaceDestination> onSelect;
  final bool compact, online;
  final String status;
  final int sessions, onlineDevices;
  final String? version;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final state = online
        ? NexDeskTokens.online(context)
        : NexDeskTokens.quiet(context);
    return Container(
      width: compact ? 64 : 212,
      padding: EdgeInsets.fromLTRB(compact ? 8 : 14, 20, compact ? 8 : 14, 16),
      decoration: BoxDecoration(
        color: NexDeskTokens.sidebar(context),
        border: Border(right: BorderSide(color: colors.outlineVariant)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: EdgeInsets.fromLTRB(compact ? 8 : 10, 2, 0, 22),
            child: Row(
              children: [
                const NexDeskMark(size: 30),
                if (!compact) ...[
                  const SizedBox(width: 10),
                  Text('NexDesk', style: theme.textTheme.titleMedium),
                ],
              ],
            ),
          ),
          Expanded(
            child: ListView(
              padding: EdgeInsets.zero,
              children: [
                for (final item in WorkspaceDestination.values)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 4),
                    child: _NavigationItem(
                      item: item,
                      active: item == destination,
                      compact: compact,
                      badge: switch (item) {
                        WorkspaceDestination.wall => sessions,
                        WorkspaceDestination.devices => onlineDevices,
                        _ => null,
                      },
                      onSelected: () => onSelect(item),
                    ),
                  ),
              ],
            ),
          ),
          const Divider(height: 22),
          Tooltip(
            message: status,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              decoration: BoxDecoration(
                color: colors.surfaceContainer,
                borderRadius: BorderRadius.circular(NexDeskTokens.radiusSm),
              ),
              child: Row(
                mainAxisAlignment: compact
                    ? MainAxisAlignment.center
                    : MainAxisAlignment.start,
                children: [
                  Container(
                    width: 7,
                    height: 7,
                    decoration: BoxDecoration(
                      color: state,
                      shape: BoxShape.circle,
                      boxShadow: [
                        if (online)
                          BoxShadow(
                            color: state.withValues(alpha: .16),
                            spreadRadius: 3,
                          ),
                      ],
                    ),
                  ),
                  if (!compact) ...[
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        status,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.bodySmall,
                      ),
                    ),
                  ],
                ],
              ),
            ),
          ),
          if (!compact && version != null)
            Padding(
              padding: const EdgeInsets.only(left: 10, top: 8),
              child: Text(
                version!.startsWith('v') ? version! : 'v$version',
                style: theme.textTheme.bodySmall,
              ),
            ),
        ],
      ),
    );
  }
}

class _NavigationItem extends StatelessWidget {
  const _NavigationItem({
    required this.item,
    required this.active,
    required this.compact,
    required this.badge,
    required this.onSelected,
  });
  final WorkspaceDestination item;
  final bool active, compact;
  final int? badge;
  final VoidCallback onSelected;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final tint = active ? colors.primary : colors.onSurfaceVariant;
    return Semantics(
      selected: active,
      child: Tooltip(
        message: compact ? item.label : '',
        child: Stack(
          children: [
            SizedBox(
              height: 40,
              width: double.infinity,
              child: TextButton(
                style: TextButton.styleFrom(
                  alignment: compact ? Alignment.center : Alignment.centerLeft,
                  foregroundColor: tint,
                  backgroundColor: active
                      ? colors.primaryContainer
                      : Colors.transparent,
                  side: BorderSide(
                    color: active
                        ? NexDeskTokens.accentBorder.withValues(alpha: .35)
                        : Colors.transparent,
                  ),
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(10),
                  ),
                  padding: const EdgeInsets.symmetric(horizontal: 11),
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                ),
                onPressed: onSelected,
                child: Row(
                  mainAxisSize: compact ? MainAxisSize.min : MainAxisSize.max,
                  children: [
                    Icon(item.icon, size: 18),
                    if (!compact) ...[
                      const SizedBox(width: 11),
                      Expanded(
                        child: Text(
                          item.label,
                          style: TextStyle(
                            fontSize: 14,
                            fontWeight: active
                                ? FontWeight.w600
                                : FontWeight.w500,
                          ),
                        ),
                      ),
                      if (badge != null)
                        Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 8,
                            vertical: 1,
                          ),
                          decoration: BoxDecoration(
                            color: active
                                ? colors.surface
                                : colors.primaryContainer,
                            borderRadius: BorderRadius.circular(90),
                          ),
                          child: Text(
                            '$badge',
                            style: TextStyle(
                              color: colors.primary,
                              fontSize: 11.5,
                            ),
                          ),
                        ),
                    ],
                  ],
                ),
              ),
            ),
            if (active)
              Positioned(
                left: 0,
                top: 9,
                bottom: 9,
                child: IgnorePointer(
                  child: Container(
                    width: 3,
                    decoration: BoxDecoration(
                      color: colors.primary,
                      borderRadius: const BorderRadius.horizontal(
                        right: Radius.circular(4),
                      ),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}
