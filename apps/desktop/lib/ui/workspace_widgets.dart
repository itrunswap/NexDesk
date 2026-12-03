import 'package:flutter/material.dart';

import 'nexdesk_theme.dart';

class WorkspacePage extends StatelessWidget {
  const WorkspacePage({
    super.key,
    required this.title,
    this.subtitle,
    this.badge,
    this.actions,
    this.scroll = true,
    required this.child,
  });

  final String title;
  final String? subtitle;
  final Widget? badge, actions;
  final bool scroll;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final text = Theme.of(context).textTheme;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(26, 22, 26, 16),
          child: LayoutBuilder(
            builder: (context, size) {
              final heading = Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Wrap(
                    spacing: 10,
                    runSpacing: 6,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      Text(title, style: text.titleLarge),
                      ?badge,
                    ],
                  ),
                  if (subtitle case final note?) ...[
                    const SizedBox(height: 4),
                    Text(note, style: text.bodySmall),
                  ],
                ],
              );
              if (actions == null) return heading;
              if (size.maxWidth < 485) {
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [heading, const SizedBox(height: 12), actions!],
                );
              }
              return Row(
                children: [
                  Expanded(child: heading),
                  const SizedBox(width: 14),
                  actions!,
                ],
              );
            },
          ),
        ),
        Expanded(
          child: scroll
              ? SingleChildScrollView(
                  padding: const EdgeInsets.fromLTRB(26, 0, 26, 26),
                  child: child,
                )
              : Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 26),
                  child: child,
                ),
        ),
      ],
    );
  }
}

class WorkspaceCard extends StatelessWidget {
  const WorkspaceCard({
    super.key,
    this.padding = const EdgeInsets.all(22),
    required this.child,
  });

  final EdgeInsetsGeometry padding;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Container(
      padding: padding,
      decoration: BoxDecoration(
        color: theme.colorScheme.surface,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: theme.colorScheme.outlineVariant),
        boxShadow: [
          BoxShadow(
            color: theme.brightness == Brightness.light
                ? const Color(0x0C2D2210)
                : const Color(0x20000000),
            blurRadius: 10,
            offset: const Offset(0, 2),
          ),
        ],
      ),
      child: Material(type: MaterialType.transparency, child: child),
    );
  }
}

class PillBadge extends StatelessWidget {
  const PillBadge(this.label, {super.key, this.color, this.dot = false});

  final String label;
  final Color? color;
  final bool dot;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final ink = color ?? colors.primary;
    return DecoratedBox(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(100),
        color: color == null
            ? colors.primaryContainer
            : ink.withValues(alpha: .11),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (dot) ...[
              Icon(Icons.circle, color: ink, size: 6),
              const SizedBox(width: 5),
            ],
            Text(
              label,
              style: TextStyle(
                color: ink,
                fontSize: 11.5,
                fontWeight: FontWeight.w600,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class WarmSwitch extends StatelessWidget {
  const WarmSwitch({
    super.key,
    required this.value,
    required this.label,
    required this.onChanged,
  });

  final bool value;
  final String label;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Semantics(
      label: label,
      toggled: value,
      child: Tooltip(
        message: label,
        child: InkWell(
          borderRadius: BorderRadius.circular(100),
          onTap: onChanged == null ? null : () => onChanged!(!value),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 5),
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 140),
              width: 36,
              height: 20,
              padding: const EdgeInsets.all(2),
              alignment: value ? Alignment.centerRight : Alignment.centerLeft,
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(100),
                color: value
                    ? colors.primary
                    : Theme.of(context).brightness == Brightness.light
                    ? const Color(0xFFDBD3C5)
                    : colors.outline,
              ),
              child: DecoratedBox(
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: onChanged == null
                      ? NexDeskTokens.quiet(context)
                      : Colors.white,
                ),
                child: const SizedBox.square(dimension: 16),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
