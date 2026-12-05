import 'package:flutter/widgets.dart';

import '../theme/nd_theme.dart';
import 'nd_tappable.dart';

class NdSwitch extends StatelessWidget {
  const NdSwitch({
    super.key,
    required this.value,
    required this.label,
    required this.onChanged,
    this.showLabel = false,
  });

  final bool value;
  final String label;
  final ValueChanged<bool>? onChanged;
  final bool showLabel;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return NdTappable(
      semanticLabel: showLabel ? null : label,
      button: false,
      toggled: value,
      onPressed: onChanged == null ? null : () => onChanged!(!value),
      builder: (context, states) {
        final focused = states.contains(WidgetState.focused);
        return Opacity(
          opacity: onChanged == null ? .42 : 1,
          child: Row(
            mainAxisSize: MainAxisSize.min,
            spacing: NdSpace.sm,
            children: [
              if (showLabel)
                Flexible(
                  child: Text(
                    label,
                    style: NdTextStyle.body.copyWith(color: p.text),
                  ),
                ),
              AnimatedContainer(
                duration: NdMotion.toggle,
                curve: NdMotion.slide,
                width: 32,
                height: 18,
                padding: const EdgeInsets.all(1),
                decoration: BoxDecoration(
                  color: value ? p.accent : p.borderStrong,
                  borderRadius: BorderRadius.circular(NdRadius.lg),
                  border: Border.all(
                    color: focused
                        ? p.borderFocus
                        : value
                        ? p.accent
                        : p.border,
                  ),
                  boxShadow: [
                    BoxShadow(
                      color: focused
                          ? p.focusHalo
                          : p.focusHalo.withValues(alpha: 0),
                      spreadRadius: 1.5,
                    ),
                  ],
                ),
                child: AnimatedAlign(
                  duration: NdMotion.toggle,
                  curve: NdMotion.slide,
                  alignment: value
                      ? Alignment.centerRight
                      : Alignment.centerLeft,
                  child: const DecoratedBox(
                    decoration: BoxDecoration(
                      color: NexDeskPalette.switchThumb,
                      shape: BoxShape.circle,
                    ),
                    child: SizedBox.square(dimension: 14),
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}
