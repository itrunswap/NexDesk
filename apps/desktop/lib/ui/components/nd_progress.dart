import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';

class NdProgress extends StatelessWidget {
  const NdProgress({super.key, this.value, this.label});

  final double? value;
  final String? label;

  @override
  Widget build(BuildContext context) => LinearProgressIndicator(
    minHeight: 6,
    borderRadius: BorderRadius.circular(NdRadius.sm),
    color: context.nd.accent,
    backgroundColor: context.nd.bgSubtle,
    semanticsLabel: label,
    value: value,
  );
}
