import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';
import 'nd_tappable.dart';

class NdSegmented<T> extends StatelessWidget {
  const NdSegmented({
    super.key,
    required this.value,
    required this.options,
    required this.onChanged,
  });

  final T value;
  final Map<T, String> options;
  final ValueChanged<T>? onChanged;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final hover = Color.alphaBlend(p.bgHover, p.bgSubtle);
    return Container(
      padding: const EdgeInsets.all(3),
      decoration: BoxDecoration(
        color: p.bgSubtle,
        border: Border.all(color: p.isDark ? p.border : NexDeskPalette.clear),
        borderRadius: BorderRadius.circular(NdRadius.md),
      ),
      child: Wrap(
        spacing: NdSpace.xs,
        runSpacing: NdSpace.xs,
        children: [
          for (final entry in options.entries)
            NdTappable(
              key: ValueKey(entry.key),
              selected: entry.key == value,
              onPressed: onChanged == null ? null : () => onChanged!(entry.key),
              builder: (context, states) {
                final selected = states.contains(WidgetState.selected);
                final style = NdTextStyle.inheritFont(
                  context,
                  NdTextStyle.label.copyWith(
                    color: onChanged == null
                        ? p.textMuted
                        : selected
                        ? p.text
                        : p.textSecondary,
                  ),
                );
                return AnimatedContainer(
                  duration: NdMotion.selection,
                  curve: NdMotion.slide,
                  constraints: const BoxConstraints(minHeight: 28),
                  padding: const EdgeInsets.symmetric(horizontal: NdSpace.sm),
                  decoration: BoxDecoration(
                    color: selected
                        ? p.bgCard
                        : states.contains(WidgetState.hovered)
                        ? hover
                        : p.bgSubtle,
                    borderRadius: BorderRadius.circular(NdRadius.sm),
                    border: Border.all(
                      color: states.contains(WidgetState.focused)
                          ? p.borderFocus
                          : p.borderFocus.withValues(alpha: 0),
                    ),
                    boxShadow: [
                      BoxShadow(
                        color: selected
                            ? p.shadow
                            : p.shadow.withValues(alpha: 0),
                        blurRadius: 4,
                        offset: const Offset(0, 1),
                      ),
                    ],
                  ),
                  // Size to the label so the segments can wrap in narrow panes.
                  child: Align(
                    widthFactor: 1,
                    child: AnimatedDefaultTextStyle(
                      duration: NdMotion.selection,
                      curve: NdMotion.slide,
                      style: style,
                      child: Text(entry.value, overflow: TextOverflow.ellipsis),
                    ),
                  ),
                );
              },
            ),
        ],
      ),
    );
  }
}
