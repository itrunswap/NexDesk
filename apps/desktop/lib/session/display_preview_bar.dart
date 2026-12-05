import 'package:flutter/material.dart';

import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'session_display_modes.dart';

class DisplayPreviewBar extends StatelessWidget {
  const DisplayPreviewBar(this.modes, {super.key});
  final SessionDisplayModes modes;
  @override
  Widget build(BuildContext context) {
    final trial = modes.preview!;
    return Padding(
      padding: const EdgeInsets.symmetric(
        horizontal: NdSpace.lg,
        vertical: NdSpace.xs,
      ),
      child: Wrap(
        spacing: NdSpace.sm,
        runSpacing: NdSpace.xs,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Text('保留 ${trial.mode.sizeLabel}？${modes.seconds} 秒后恢复'),
          const SizedBox(width: NdSpace.xs),
          SizedBox(
            width: 140,
            child: NdCheckbox(
              label: '记住此选择',
              value: modes.remember,
              onChanged: modes.busy ? null : modes.setRemember,
            ),
          ),
          NdButton(
            variant: NdButtonVariant.accent,
            onPressed: !modes.busy && modes.canConfirm
                ? () => modes.finish(confirm: true)
                : null,
            child: const Text('保留'),
          ),
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: modes.busy ? null : () => modes.finish(confirm: false),
            child: const Text('恢复'),
          ),
          if (modes.issue case final issue?)
            Text(issue, style: Theme.of(context).textTheme.bodySmall),
        ],
      ),
    );
  }
}
