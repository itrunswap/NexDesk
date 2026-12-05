import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';

@immutable
class NdTableRow {
  const NdTableRow({
    required this.cells,
    this.key,
    this.selected = false,
    this.onPressed,
  });

  final List<Widget> cells;
  final LocalKey? key;
  final bool selected;
  final VoidCallback? onPressed;
}

class NdDataTable extends StatelessWidget {
  const NdDataTable({
    super.key,
    required this.headings,
    required this.rows,
    this.numericColumns = const {},
  });

  final List<String> headings;
  final List<NdTableRow> rows;
  final Set<int> numericColumns;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return LayoutBuilder(
      builder: (_, size) => SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        child: ConstrainedBox(
          constraints: BoxConstraints(
            minWidth: size.hasBoundedWidth ? size.maxWidth : 0,
          ),
          child: DataTable(
            showCheckboxColumn: false,
            headingRowHeight: 32,
            dataRowMinHeight: 36,
            dataRowMaxHeight: 44,
            horizontalMargin: NdSpace.md,
            columnSpacing: NdSpace.lg,
            dividerThickness: NexDeskPalette.line,
            headingRowColor: WidgetStatePropertyAll(p.bgSubtle),
            headingTextStyle: NdTextStyle.tableHeader.copyWith(
              color: p.textSecondary,
            ),
            dataTextStyle: NdTextStyle.body.copyWith(color: p.text),
            columns: [
              for (final (index, title) in headings.indexed)
                DataColumn(
                  label: Text(title),
                  numeric: numericColumns.contains(index),
                ),
            ],
            rows: [
              for (final row in rows)
                DataRow(
                  key: row.key,
                  selected: row.selected,
                  onSelectChanged: row.onPressed == null
                      ? null
                      : (_) => row.onPressed!(),
                  color: WidgetStateProperty.resolveWith((states) {
                    if (states.contains(WidgetState.focused)) {
                      return p.focusHalo;
                    }
                    if (states.contains(WidgetState.selected)) {
                      return p.bgActive;
                    }
                    if (states.contains(WidgetState.hovered) ||
                        states.contains(WidgetState.pressed)) {
                      return p.bgHover;
                    }
                    return null;
                  }),
                  cells: [
                    for (final (index, cell) in row.cells.indexed)
                      DataCell(
                        DefaultTextStyle.merge(
                          style: numericColumns.contains(index)
                              ? NdTextStyle.tnum
                              : null,
                          child: cell,
                        ),
                      ),
                  ],
                ),
            ],
          ),
        ),
      ),
    );
  }
}
