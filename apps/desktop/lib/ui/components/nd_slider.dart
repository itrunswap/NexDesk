import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';

class NdSlider extends StatelessWidget {
  const NdSlider({
    super.key,
    required this.value,
    required this.min,
    required this.max,
    required this.onChanged,
    this.onChangeEnd,
    this.divisions,
    this.padding,
    this.label,
    this.semanticFormatterCallback,
  });

  final double value, min, max;
  final int? divisions;
  final EdgeInsetsGeometry? padding;
  final String? label;
  final SemanticFormatterCallback? semanticFormatterCallback;
  final ValueChanged<double>? onChanged, onChangeEnd;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return Opacity(
      opacity: onChanged == null ? .42 : 1,
      child: SliderTheme(
        data: SliderTheme.of(context).copyWith(
          trackHeight: NdSpace.xs,
          activeTrackColor: p.accent,
          inactiveTrackColor: p.borderStrong,
          thumbColor: p.accent,
          overlayColor: p.focusHalo,
          thumbShape: const RoundSliderThumbShape(
            enabledThumbRadius: NdRadius.sm,
          ),
          overlayShape: const RoundSliderOverlayShape(
            overlayRadius: NdRadius.sm + 3,
          ),
          mouseCursor: WidgetStatePropertyAll(
            onChanged == null
                ? SystemMouseCursors.forbidden
                : SystemMouseCursors.click,
          ),
        ),
        child: Slider(
          value: value,
          min: min,
          max: max,
          divisions: divisions,
          label: label,
          padding: padding,
          semanticFormatterCallback: semanticFormatterCallback,
          onChanged: onChanged,
          onChangeEnd: onChangeEnd,
        ),
      ),
    );
  }
}
