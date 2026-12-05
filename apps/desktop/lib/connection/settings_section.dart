import 'package:flutter/material.dart';

import '../ui/components/nd_card.dart';
import '../ui/theme/nd_tokens.dart';

class SettingsSection extends StatelessWidget {
  const SettingsSection({
    super.key,
    required this.title,
    required this.children,
  });

  final String title;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: NdSpace.lg),
    child: NdSectionCard(
      title: title,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.sm,
        children: children,
      ),
    ),
  );
}
