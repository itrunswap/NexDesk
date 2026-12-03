import 'package:flutter/material.dart';

import 'session_display_modes.dart';

class DisplayPreviewBar extends StatelessWidget {
  const DisplayPreviewBar(this.modes, {super.key});
  final SessionDisplayModes modes;
  @override
  Widget build(BuildContext context) {
    final trial = modes.preview!;
    return Padding(
      padding: const EdgeInsets.fromLTRB(26, 0, 26, 9),
      child: Wrap(
        spacing: 9,
        runSpacing: 5,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Text('保留 ${trial.mode.sizeLabel}？${modes.seconds} 秒后恢复'),
          FilterChip(
            label: const Text('记住此选择'),
            selected: modes.remember,
            onSelected: modes.busy ? null : modes.setRemember,
          ),
          FilledButton(
            onPressed: !modes.busy && modes.canConfirm
                ? () => modes.finish(confirm: true)
                : null,
            child: const Text('保留'),
          ),
          TextButton(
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
