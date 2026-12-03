part of 'assist_page.dart';

class _AssistModes extends StatelessWidget {
  const _AssistModes({required this.selected, required this.onSelect});
  final AssistMode selected;
  final ValueChanged<AssistMode> onSelect;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Container(
      padding: const EdgeInsets.all(3),
      decoration: BoxDecoration(
        color: colors.surfaceContainerHighest,
        border: Border.all(color: colors.outlineVariant),
        borderRadius: BorderRadius.circular(11),
      ),
      child: Wrap(
        runSpacing: 3,
        children: [
          for (final (mode, icon, label) in const [
            (AssistMode.deviceId, Icons.link, '设备 ID'),
            (AssistMode.lan, Icons.lan_outlined, '局域网直连'),
          ])
            Semantics(
              selected: mode == selected,
              child: TextButton.icon(
                style: TextButton.styleFrom(
                  foregroundColor: mode == selected
                      ? colors.primary
                      : colors.onSurfaceVariant,
                  backgroundColor: mode == selected
                      ? colors.surface
                      : Colors.transparent,
                  minimumSize: const Size(0, 30),
                  padding: const EdgeInsets.symmetric(horizontal: 14),
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                ),
                onPressed: () => onSelect(mode),
                icon: Icon(icon, size: 15),
                label: Text(label),
              ),
            ),
        ],
      ),
    );
  }
}

class _AssistCard extends StatelessWidget {
  const _AssistCard({
    super.key,
    required this.minimum,
    required this.icon,
    required this.title,
    required this.subtitle,
    required this.body,
    required this.action,
    this.trailing,
  });

  final double minimum;
  final IconData icon;
  final String title, subtitle;
  final Widget body, action;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: BoxConstraints(minHeight: minimum),
    child: IntrinsicHeight(
      child: WorkspaceCard(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 52),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Container(
                    width: 40,
                    height: 40,
                    decoration: BoxDecoration(
                      color: NexDeskTokens.accentWash(context),
                      border: Border.all(
                        color: NexDeskTokens.accentBorder.withValues(
                          alpha: .28,
                        ),
                      ),
                      borderRadius: BorderRadius.circular(11),
                    ),
                    child: Icon(
                      icon,
                      size: 21,
                      color: Theme.of(context).colorScheme.primary,
                    ),
                  ),
                  const SizedBox(width: 13),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          title,
                          style: Theme.of(context).textTheme.titleMedium,
                        ),
                        const SizedBox(height: 4),
                        Text(
                          subtitle,
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ],
                    ),
                  ),
                  if (trailing != null) ...[
                    const SizedBox(width: 8),
                    trailing!,
                  ],
                ],
              ),
            ),
            const SizedBox(height: 20),
            Expanded(
              child: Align(alignment: Alignment.center, child: body),
            ),
            const SizedBox(height: 20),
            action,
          ],
        ),
      ),
    ),
  );
}

class _CredentialBox extends StatelessWidget {
  const _CredentialBox({
    required this.label,
    this.trailingLabel,
    required this.value,
    required this.actions,
    required this.stackActions,
  });
  final Widget label;
  final String? trailingLabel;
  final String value;
  final List<Widget> actions;
  final bool stackActions;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final code = Text(
      value,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: TextStyle(
        color: theme.colorScheme.onSurface,
        fontFamily: 'monospace',
        fontSize: 17,
        fontWeight: FontWeight.w700,
        letterSpacing: .4,
      ),
    );
    return Container(
      constraints: const BoxConstraints(minHeight: 102),
      padding: const EdgeInsets.symmetric(horizontal: 15, vertical: 14),
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainer,
        border: Border.all(color: theme.colorScheme.outlineVariant),
        borderRadius: BorderRadius.circular(14),
      ),
      child: Column(
        mainAxisAlignment: MainAxisAlignment.spaceBetween,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: DefaultTextStyle(
                  style: theme.textTheme.bodySmall!,
                  child: label,
                ),
              ),
              if (trailingLabel case final hint?) ...[
                const SizedBox(width: 6),
                Text(
                  hint,
                  style: TextStyle(
                    color: theme.colorScheme.primary,
                    fontSize: 12,
                  ),
                ),
              ],
            ],
          ),
          const SizedBox(height: 12),
          if (stackActions)
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                code,
                Wrap(alignment: WrapAlignment.end, children: actions),
              ],
            )
          else
            Row(
              spacing: 2,
              children: [
                Expanded(child: code),
                ...actions,
              ],
            ),
        ],
      ),
    );
  }
}

class _AssistField extends StatelessWidget {
  const _AssistField({required this.label, required this.child});
  final String label;
  final Widget child;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Text(label, style: Theme.of(context).textTheme.labelMedium),
      const SizedBox(height: 7),
      SizedBox(
        height: 26 + MediaQuery.textScalerOf(context).scale(14),
        child: child,
      ),
    ],
  );
}
