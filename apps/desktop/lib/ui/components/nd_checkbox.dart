import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';
import 'nd_icons.dart';
import 'nd_tappable.dart';

class NdCheckbox extends StatelessWidget {
  const NdCheckbox({
    super.key,
    required this.label,
    required this.value,
    required this.onChanged,
    this.subtitle,
    this.iconOnly = false,
  });

  final String label;
  final String? subtitle;
  final bool value, iconOnly;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    const radius = BorderRadius.all(Radius.circular(NdSpace.xs));
    final checkbox = NdTappable(
      onPressed: onChanged == null ? null : () => onChanged!(!value),
      button: false,
      semanticLabel: iconOnly ? label : null,
      checked: value,
      builder: (context, states) {
        final mark = DecoratedBox(
          decoration: BoxDecoration(
            color: states.contains(WidgetState.hovered) ? p.bgHover : null,
            borderRadius: radius,
          ),
          child: AnimatedContainer(
            duration: NdMotion.feedback,
            curve: NdMotion.ease,
            width: 16,
            height: 16,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              color: value ? p.accent : p.accent.withValues(alpha: 0),
              borderRadius: radius,
              border: Border.all(
                color: states.contains(WidgetState.focused)
                    ? p.borderFocus
                    : value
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
              scale: value ? 1 : .65,
              duration: NdMotion.feedback,
              curve: NdMotion.ease,
              child: AnimatedOpacity(
                opacity: value ? 1 : 0,
                duration: NdMotion.feedback,
                child: NdIcon(NdGlyph.check, size: 12, color: p.accentFg),
              ),
            ),
          ),
        );
        return Opacity(
          opacity: onChanged == null ? .42 : 1,
          child: iconOnly
              ? SizedBox.square(dimension: 28, child: Center(child: mark))
              : ConstrainedBox(
                  constraints: const BoxConstraints(minHeight: 32),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    spacing: NdSpace.sm,
                    children: [
                      mark,
                      Flexible(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Text(
                              label,
                              style: NdTextStyle.label.copyWith(color: p.text),
                            ),
                            if (subtitle case final detail?)
                              Text(
                                detail,
                                style: NdTextStyle.caption.copyWith(
                                  color: p.textSecondary,
                                ),
                              ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
        );
      },
    );
    return iconOnly && Overlay.maybeOf(context) != null
        ? Tooltip(message: label, excludeFromSemantics: true, child: checkbox)
        : checkbox;
  }
}
