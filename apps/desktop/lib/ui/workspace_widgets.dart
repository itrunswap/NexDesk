import 'package:flutter/material.dart';

import 'theme/nd_theme.dart';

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
    final p = context.nd;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(
            NdSpace.xxl,
            NdSpace.xl,
            NdSpace.xxl,
            NdSpace.lg,
          ),
          child: LayoutBuilder(
            builder: (context, size) {
              final heading = Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Wrap(
                    spacing: NdSpace.sm,
                    runSpacing: NdSpace.xs,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      Text(
                        title,
                        style: NdTextStyle.title.copyWith(color: p.text),
                      ),
                      ?badge,
                    ],
                  ),
                  if (subtitle case final note?) ...[
                    const SizedBox(height: NdSpace.xs),
                    Text(
                      note,
                      style: NdTextStyle.caption.copyWith(
                        color: p.textSecondary,
                      ),
                    ),
                  ],
                ],
              );
              if (actions == null) return heading;
              if (size.maxWidth < 485) {
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    heading,
                    const SizedBox(height: NdSpace.md),
                    actions!,
                  ],
                );
              }
              return Row(
                children: [
                  Expanded(child: heading),
                  const SizedBox(width: NdSpace.md),
                  actions!,
                ],
              );
            },
          ),
        ),
        Expanded(
          child: scroll
              ? SingleChildScrollView(
                  padding: const EdgeInsets.fromLTRB(
                    NdSpace.xxl,
                    0,
                    NdSpace.xxl,
                    NdSpace.xxl,
                  ),
                  child: child,
                )
              : Padding(
                  padding: const EdgeInsets.symmetric(horizontal: NdSpace.xxl),
                  child: child,
                ),
        ),
      ],
    );
  }
}
