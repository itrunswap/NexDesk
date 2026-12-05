import 'package:flutter/material.dart';

import '../session/cascading_menu.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'wall_controller.dart';

class SyncPopover extends StatelessWidget {
  const SyncPopover({
    super.key,
    required this.wall,
    this.onOpenChanged,
    this.compact = false,
  });

  final WallController wall;
  final ValueChanged<bool>? onOpenChanged;
  final bool compact;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: wall,
    builder: (context, _) => NdMenu(
      width: 280,
      onOpenChanged: onOpenChanged,
      anchor: (menu) => compact
          ? NdIconButton(
              icon: Icons.sync,
              tooltip: wall.syncEnabled ? '同步已开启' : '群控同步',
              active: wall.syncEnabled,
              onPressed: wall.tiles.isEmpty ? null : menu.toggle,
            )
          : NdButton(
              onPressed: wall.tiles.isEmpty ? null : menu.toggle,
              icon: Icons.sync,
              active: wall.syncEnabled,
              trailing: const Icon(Icons.expand_more, size: 16),
              child: const Text('同步'),
            ),
      items: [
        Padding(
          padding: const EdgeInsets.all(NdSpace.sm),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: NdSpace.sm,
            children: [
              Row(
                children: [
                  Expanded(
                    child: Text(
                      '群控同步',
                      style: Theme.of(context).textTheme.titleSmall,
                    ),
                  ),
                  NdSwitch(
                    value: wall.syncEnabled,
                    label: '群控同步',
                    onChanged: wall.setSyncEnabled,
                  ),
                ],
              ),
              Text(
                '勾选同步目标。在墙上轻控已选中的画面，或双击进入专注视图。只有已授权键鼠的设备会接收输入。',
                style: Theme.of(context).textTheme.bodySmall,
              ),
              for (final session in wall.tiles)
                ListenableBuilder(
                  listenable: session,
                  builder: (context, _) => NdCheckbox(
                    label: session.label,
                    value: wall.syncTarget(session),
                    onChanged: !session.canControl && !wall.syncTarget(session)
                        ? null
                        : (value) => wall.setSyncTarget(session, value),
                    subtitle: session.canControl ? null : '当前不可控制',
                  ),
                ),
            ],
          ),
        ),
      ],
    ),
  );
}
