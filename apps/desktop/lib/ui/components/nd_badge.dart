import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';

enum NdBadgeTone { neutral, green, blue, purple, amber, danger }

class NdBadge extends StatelessWidget {
  const NdBadge(
    this.label, {
    super.key,
    this.tone = NdBadgeTone.neutral,
    this.dot = false,
    this.mono = false,
  });

  final String label;
  final NdBadgeTone tone;
  final bool dot, mono;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final (ink, solid) = switch (tone) {
      NdBadgeTone.neutral => (p.textSecondary, p.textMuted),
      NdBadgeTone.green => (p.greenText, p.green),
      NdBadgeTone.blue => (p.accentText, p.accent),
      NdBadgeTone.purple => (p.purpleText, p.purple),
      NdBadgeTone.amber => (p.amberText, p.amber),
      NdBadgeTone.danger => (p.dangerText, p.danger),
    };
    final fill = switch (tone) {
      NdBadgeTone.neutral => p.badgeNeutral,
      NdBadgeTone.blue => p.accentSoft,
      _ => solid.withValues(alpha: .12),
    };
    return Container(
      height: 20,
      padding: const EdgeInsets.symmetric(horizontal: NdSpace.sm),
      decoration: BoxDecoration(
        color: fill,
        borderRadius: BorderRadius.circular(NdRadius.filled),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        spacing: NdSpace.xs,
        children: [
          if (dot) NdStatusDot(color: solid, pulse: tone == NdBadgeTone.green),
          Flexible(
            child: Text(
              label,
              overflow: TextOverflow.ellipsis,
              style: NdTextStyle.caption
                  .merge(mono ? NdTextStyle.mono : NdTextStyle.tnum)
                  .copyWith(color: ink),
            ),
          ),
        ],
      ),
    );
  }
}

class NdStatusDot extends StatelessWidget {
  const NdStatusDot({super.key, required this.color, this.pulse = false});

  final Color color;
  final bool pulse;

  @override
  Widget build(BuildContext context) => TweenAnimationBuilder<double>(
    key: ValueKey(pulse),
    tween: Tween(begin: pulse ? 1 : 0, end: 0),
    duration: const Duration(milliseconds: 700),
    curve: NdMotion.ease,
    builder: (_, glow, _) => DecoratedBox(
      decoration: BoxDecoration(
        color: color,
        shape: BoxShape.circle,
        boxShadow: [
          if (glow > 0)
            BoxShadow(
              color: color.withValues(alpha: .30 * glow),
              spreadRadius: 3,
            ),
        ],
      ),
      child: const SizedBox.square(dimension: 6),
    ),
  );
}
