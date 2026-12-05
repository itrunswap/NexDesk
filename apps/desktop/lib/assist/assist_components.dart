part of 'assist_page.dart';

class _AssistSection extends StatelessWidget {
  const _AssistSection({
    super.key,
    required this.icon,
    required this.title,
    required this.child,
    this.actions = const [],
  });

  final NdGlyph icon;
  final String title;
  final Widget child;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    spacing: NdSpace.md,
    children: [
      Row(
        spacing: NdSpace.sm,
        children: [
          NdIcon(icon, size: 18, color: context.nd.accentText),
          Expanded(
            child: Semantics(
              header: true,
              child: Text(title, style: NdTextStyle.heading),
            ),
          ),
          ...actions,
        ],
      ),
      child,
    ],
  );
}

class _CredentialBox extends StatelessWidget {
  const _CredentialBox({
    required this.label,
    this.trailingLabel,
    required this.value,
    required this.actions,
    required this.stackActions,
    this.valueStyle = NdTextStyle.identifier,
  });

  final Widget label;
  final String? trailingLabel;
  final String value;
  final List<Widget> actions;
  final bool stackActions;
  final TextStyle valueStyle;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final code = Text(
      value,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: valueStyle.copyWith(color: p.text),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: NdSpace.xs,
      children: [
        ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 28),
          child: Row(
            spacing: NdSpace.xs,
            children: [
              Expanded(
                child: DefaultTextStyle.merge(
                  style: NdTextStyle.caption.copyWith(color: p.textSecondary),
                  child: Align(
                    alignment: AlignmentDirectional.centerStart,
                    child: label,
                  ),
                ),
              ),
              if (trailingLabel case final hint?) NdBadge(hint),
            ],
          ),
        ),
        if (stackActions && actions.isNotEmpty) ...[
          code,
          Wrap(children: actions),
        ] else
          Row(
            spacing: NdSpace.xs,
            children: [
              Expanded(child: code),
              ...actions,
            ],
          ),
      ],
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
    spacing: NdSpace.xs,
    children: [
      Text(
        label,
        style: NdTextStyle.caption.copyWith(color: context.nd.textSecondary),
      ),
      child,
    ],
  );
}
