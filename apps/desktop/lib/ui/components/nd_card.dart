import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';

class NdCard extends StatelessWidget {
  const NdCard({
    super.key,
    required this.child,
    this.header,
    this.padding = const EdgeInsets.all(NdSpace.lg),
    this.clipBehavior = Clip.none,
    this.active = false,
    this.filled = false,
  });

  final Widget child;
  final Widget? header;
  final EdgeInsetsGeometry padding;
  final Clip clipBehavior;
  final bool active, filled;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final radius = filled ? NdRadius.filled : NdRadius.lg;
    return Container(
      clipBehavior: clipBehavior,
      decoration: BoxDecoration(
        color: filled ? p.bgSubtle : p.bgCard,
        borderRadius: BorderRadius.circular(radius),
        border: filled
            ? null
            : Border.all(color: active ? p.borderFocus : p.border),
      ),
      child: Material(
        type: MaterialType.transparency,
        child: Stack(
          fit: StackFit.passthrough,
          children: [
            Padding(
              padding: padding,
              child: header == null
                  ? child
                  : Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      spacing: NdSpace.md,
                      children: [header!, child],
                    ),
            ),
            if (p.isDark && !filled)
              Positioned(
                top: 0,
                left: NdRadius.lg,
                right: NdRadius.lg,
                height: 1,
                child: IgnorePointer(child: ColoredBox(color: p.highlight)),
              ),
          ],
        ),
      ),
    );
  }
}

class NdSectionCard extends StatelessWidget {
  const NdSectionCard({
    super.key,
    required this.title,
    required this.child,
    this.description,
    this.padding = const EdgeInsets.all(NdSpace.lg),
    this.filled = false,
  });

  final String title;
  final String? description;
  final Widget child;
  final EdgeInsetsGeometry padding;
  final bool filled;

  @override
  Widget build(BuildContext context) => NdCard(
    padding: padding,
    filled: filled,
    header: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: NdSpace.xs,
      children: [
        Text(
          title,
          style: NdTextStyle.heading.copyWith(color: context.nd.text),
        ),
        if (description case final text?)
          Text(
            text,
            style: NdTextStyle.caption.copyWith(
              color: context.nd.textSecondary,
            ),
          ),
      ],
    ),
    child: child,
  );
}
