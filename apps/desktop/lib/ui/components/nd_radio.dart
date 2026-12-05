import 'package:flutter/widgets.dart';

import '../theme/nd_theme.dart';
import 'nd_tappable.dart';

class NdRadio<T> extends StatelessWidget {
  const NdRadio({
    super.key,
    required this.value,
    required this.groupValue,
    required this.label,
    required this.onChanged,
  });

  final T value;
  final T? groupValue;
  final String label;
  final ValueChanged<T>? onChanged;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final checked = groupValue == value;
    return NdTappable(
      button: false,
      checked: checked,
      inMutuallyExclusiveGroup: true,
      onPressed: onChanged == null
          ? null
          : () {
              if (!checked) onChanged!(value);
            },
      builder: (context, states) => Opacity(
        opacity: onChanged == null ? .42 : 1,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 32),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            spacing: NdSpace.sm,
            children: [
              AnimatedContainer(
                duration: NdMotion.feedback,
                curve: NdMotion.ease,
                width: 16,
                height: 16,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: states.contains(WidgetState.hovered)
                      ? p.bgHover
                      : p.bgHover.withValues(alpha: 0),
                  border: Border.all(
                    color: states.contains(WidgetState.focused)
                        ? p.borderFocus
                        : checked
                        ? p.accent
                        : p.borderStrong,
                  ),
                  boxShadow: [
                    BoxShadow(
                      color: states.contains(WidgetState.focused)
                          ? p.focusHalo
                          : p.focusHalo.withValues(alpha: 0),
                      spreadRadius: 1.5,
                    ),
                  ],
                ),
                child: AnimatedScale(
                  scale: checked ? 1 : 0,
                  duration: NdMotion.feedback,
                  curve: NdMotion.ease,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: p.accent,
                      shape: BoxShape.circle,
                    ),
                    child: const SizedBox.square(dimension: 8),
                  ),
                ),
              ),
              Flexible(
                child: Text(
                  label,
                  style: NdTextStyle.label.copyWith(color: p.text),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
