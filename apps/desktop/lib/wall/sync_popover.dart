import 'package:flutter/material.dart';

import '../ui/anchored_popover.dart';
import '../ui/workspace_widgets.dart';
import 'wall_controller.dart';

class SyncPopover extends StatelessWidget {
  const SyncPopover({super.key, required this.wall, this.onOpen});

  final WallController wall;
  final VoidCallback? onOpen;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: wall,
    builder: (context, _) => AnchoredPopover(
      width: 280,
      onOpen: onOpen,
      anchor: (context, menu) => OutlinedButton.icon(
        onPressed: wall.tiles.isEmpty
            ? null
            : () => menu.isOpen ? menu.close() : menu.open(),
        icon: const Icon(Icons.sync, size: 17),
        label: Row(
          mainAxisSize: MainAxisSize.min,
          spacing: 5,
          children: [
            Text(wall.syncEnabled ? '同步已开启' : '同步'),
            const Icon(Icons.expand_more, size: 16),
          ],
        ),
      ),
      panel: (context, _) => ListenableBuilder(
        listenable: wall,
        builder: (context, _) => Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 8,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    '群控同步',
                    style: Theme.of(context).textTheme.titleSmall,
                  ),
                ),
                WarmSwitch(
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
                builder: (context, _) => CheckboxListTile(
                  dense: true,
                  contentPadding: EdgeInsets.zero,
                  controlAffinity: ListTileControlAffinity.leading,
                  value: wall.syncTarget(session),
                  onChanged: !session.canControl && !wall.syncTarget(session)
                      ? null
                      : (value) => wall.setSyncTarget(session, value == true),
                  title: Text(session.label, overflow: TextOverflow.ellipsis),
                  subtitle: session.canControl ? null : const Text('当前不可控制'),
                ),
              ),
          ],
        ),
      ),
    ),
  );
}
