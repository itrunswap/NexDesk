import 'package:flutter/material.dart';

import '../ui/components/nd_switch.dart';
import '../ui/theme/nd_tokens.dart';
import 'native_collaboration.dart';

class CapabilityChoices extends StatelessWidget {
  const CapabilityChoices({
    super.key,
    required this.available,
    required this.selected,
    required this.onChanged,
  });

  final int available;
  final int selected;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.start,
    spacing: NdSpace.sm,
    children: [
      for (final capability in CollaborationCapability.values)
        if (available & capability.bit != 0)
          NdSwitch(
            label: capability.label,
            showLabel: true,
            value: selected & capability.bit != 0,
            onChanged: (checked) => onChanged(
              checked ? selected | capability.bit : selected & ~capability.bit,
            ),
          ),
    ],
  );
}
