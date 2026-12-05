import 'package:flutter/material.dart';

import '../ui/anchored_popover.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'wall_controller.dart';

class ColumnPickerPopover extends StatelessWidget {
  const ColumnPickerPopover({
    super.key,
    required this.wall,
    this.compact = false,
  });
  final WallController wall;
  final bool compact;

  @override
  Widget build(BuildContext context) => AnchoredPopover(
    width: 270,
    anchor: (_, menu) => compact
        ? NdIconButton(
            icon: Icons.view_column_outlined,
            tooltip: wall.columns == 0 ? '自动列数' : '${wall.columns} 列',
            onPressed: () => menu.isOpen ? menu.close() : menu.open(),
          )
        : NdButton(
            onPressed: () => menu.isOpen ? menu.close() : menu.open(),
            icon: Icons.view_column_outlined,
            trailing: const Icon(Icons.expand_more, size: 16),
            child: Text(
              wall.columns == 0 ? '自动列数' : '${wall.columns} 列',
              style: NdTextStyle.tnum,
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
