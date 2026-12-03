import 'package:flutter/material.dart';

import '../ui/anchored_popover.dart';
import 'wall_controller.dart';

class ColumnPickerPopover extends StatelessWidget {
  const ColumnPickerPopover({super.key, required this.wall});
  final WallController wall;

  @override
  Widget build(BuildContext context) => AnchoredPopover(
    width: 270,
    anchor: (_, menu) => OutlinedButton.icon(
      onPressed: () => menu.isOpen ? menu.close() : menu.open(),
      icon: const Icon(Icons.view_column_outlined, size: 17),
      label: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(wall.columns == 0 ? '自动列数' : '${wall.columns} 列'),
          const Icon(Icons.expand_more, size: 16),
        ],
      ),
    ),
    panel: (_, menu) => PopoverGrid(
      columns: 4,
      children: [
        for (final columns in const [0, 2, 3, 4, 5, 6, 7, 8])
          PopoverOption(
            columns == 0 ? '自动' : '$columns',
            selected: columns == wall.columns,
            onPressed: () {
              wall.setColumns(columns);
              menu.close();
            },
          ),
      ],
    ),
  );
}
