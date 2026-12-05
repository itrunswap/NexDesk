import 'package:flutter/material.dart';

import '../theme/nd_theme.dart';
import 'nd_icons.dart';
import 'nd_tappable.dart';

enum NdButtonVariant {
  primary,
  accent,
  secondary,
  subtle,
  ghost,
  navigation,
  danger,
}

enum NdButtonSize {
  sm(28),
  md(32),
  lg(36);

  const NdButtonSize(this.height);
  final double height;
}

class NdButton extends StatelessWidget {
  const NdButton({
    super.key,
    required this.child,
    required this.onPressed,
    this.variant = NdButtonVariant.secondary,
    this.size = NdButtonSize.md,
    this.icon,
    this.glyph,
    this.trailing,
    this.active = false,
    this.loading = false,
    this.alignment = Alignment.center,
    this.padding,
    this.expand = false,
    this.height,
    this.keepAccentWhenDisabled = false,
  }) : assert(icon == null || glyph == null);

  final Widget child;
  final VoidCallback? onPressed;
  final NdButtonVariant variant;
  final NdButtonSize size;
  final IconData? icon;
  final NdGlyph? glyph;
  final Widget? trailing;
  final bool active, loading, expand;
  final AlignmentGeometry alignment;
  final EdgeInsetsGeometry? padding;
  final double? height;
  final bool keepAccentWhenDisabled;

  @override
  Widget build(BuildContext context) => _NdButton(
    onPressed: onPressed,
    variant: variant,
    size: size,
    active: active,
    loading: loading,
    alignment: alignment,
    padding: padding,
    height: height,
    keepAccentWhenDisabled: keepAccentWhenDisabled,
    child: Row(
      mainAxisSize: expand ? MainAxisSize.max : MainAxisSize.min,
      spacing: NdSpace.sm,
      children: [
        if (loading)
          const _Progress()
        else if (glyph case final leading?)
          NdIcon(leading, size: 16, filled: active)
        else if (icon case final leading?)
          Icon(leading, size: 16),
        if (expand) Expanded(child: child) else Flexible(child: child),
        ?trailing,
      ],
    ),
  );
}

class NdIconButton extends StatelessWidget {
  const NdIconButton({
    super.key,
    this.icon,
    this.glyph,
    required this.tooltip,
    required this.onPressed,
    this.variant = NdButtonVariant.ghost,
    this.size = NdButtonSize.md,
    this.active = false,
    this.loading = false,
  }) : assert((icon == null) != (glyph == null));

  final IconData? icon;
  final NdGlyph? glyph;
  final String tooltip;
  final VoidCallback? onPressed;
  final NdButtonVariant variant;
  final NdButtonSize size;
  final bool active, loading;

  @override
  Widget build(BuildContext context) {
    final button = _NdButton(
      onPressed: onPressed,
      variant: variant,
      size: size,
      active: active,
      loading: loading,
      square: true,
      semanticLabel: tooltip,
      child: loading
          ? const _Progress()
          : switch (glyph) {
              final leading? => NdIcon(leading, size: 16, filled: active),
              null => Icon(icon, size: 16),
            },
    );
    return Overlay.maybeOf(context) == null
        ? button
        : Tooltip(message: tooltip, excludeFromSemantics: true, child: button);
  }
}

class _Progress extends StatelessWidget {
  const _Progress();

  @override
  Widget build(BuildContext context) => SizedBox.square(
    dimension: 13,
    child: CircularProgressIndicator(
      strokeWidth: 1.5,
      color: DefaultTextStyle.of(context).style.color,
    ),
  );
}

class _NdButton extends StatelessWidget {
  const _NdButton({
    required this.onPressed,
    required this.variant,
    required this.size,
    required this.active,
    required this.loading,
    required this.child,
    this.square = false,
    this.alignment = Alignment.center,
    this.padding,
    this.height,
    this.keepAccentWhenDisabled = false,
    this.semanticLabel,
  });

  final VoidCallback? onPressed;
  final NdButtonVariant variant;
  final NdButtonSize size;
  final bool active, loading, square;
  final AlignmentGeometry alignment;
  final EdgeInsetsGeometry? padding;
  final double? height;
  final bool keepAccentWhenDisabled;
  final String? semanticLabel;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final outlined = variant == NdButtonVariant.secondary;
    final navigation = variant == NdButtonVariant.navigation;
    final (fill, ink, hover) = switch (variant) {
      NdButtonVariant.primary => (p.primary, p.primaryFg, p.primaryHover),
      NdButtonVariant.accent => (p.accent, p.accentFg, p.accentHover),
      NdButtonVariant.secondary => (p.bgCard, p.text, p.bgHover),
      NdButtonVariant.subtle => (p.bgSubtle, p.textSecondary, p.bgHover),
      NdButtonVariant.ghost => (
        active ? p.bgActive : p.bgHover.withValues(alpha: 0),
        p.text,
        p.bgHover,
      ),
      NdButtonVariant.navigation => (
        active ? p.accentSoft : NexDeskPalette.clear,
        active ? p.accentText : p.textSecondary,
        p.bgHover,
      ),
      NdButtonVariant.danger => (
        p.danger.withValues(alpha: 0),
        p.dangerText,
        p.danger.withValues(alpha: .12),
      ),
    };
    final radius = BorderRadius.circular(switch (variant) {
      NdButtonVariant.accent ||
      NdButtonVariant.subtle ||
      NdButtonVariant.navigation => NdRadius.md,
      _ => NdRadius.sm,
    });
    final enabled = onPressed != null && !loading;
    final insets =
        padding ??
        (square
            ? EdgeInsets.zero
            : EdgeInsets.symmetric(
                horizontal: size == NdButtonSize.sm ? NdSpace.sm : NdSpace.md,
              ));
    final width = square ? size.height : null;
    final style = NdTextStyle.inheritFont(
      context,
      (navigation ? NdTextStyle.label : NdTextStyle.button).copyWith(
        color: ink,
      ),
    );
    return Opacity(
      opacity: enabled || loading || keepAccentWhenDisabled ? 1 : .42,
      child: NdTappable(
        onPressed: enabled ? onPressed : null,
        selected: active ? true : null,
        semanticLabel: semanticLabel,
        builder: (context, states) {
          final hovered = states.contains(WidgetState.hovered);
          final highlighted = hovered || states.contains(WidgetState.pressed);
          final decoration = BoxDecoration(
            color: navigation
                ? (!active && hovered ? hover : fill)
                : (highlighted ? Color.alphaBlend(hover, fill) : fill),
            borderRadius: radius,
            border: Border.all(
              color:
                  states.contains(WidgetState.focused) || (active && outlined)
                  ? p.borderFocus
                  : outlined
                  ? p.borderStrong
                  : navigation
                  ? NexDeskPalette.clear
                  : p.borderFocus.withValues(alpha: 0),
            ),
          );
          final label = Builder(
            builder: (context) => IconTheme.merge(
              data: IconThemeData(
                color: DefaultTextStyle.of(context).style.color,
              ),
              child: child,
            ),
          );
          final content = Align(
            alignment: alignment,
            widthFactor: 1,
            child: navigation
                ? DefaultTextStyle(style: style, child: label)
                : AnimatedDefaultTextStyle(
                    duration: NdMotion.feedback,
                    curve: NdMotion.ease,
                    style: style,
                    child: label,
                  ),
          );
          if (navigation) {
            return Container(
              width: width,
              height: height ?? size.height,
              padding: insets,
              decoration: decoration,
              child: content,
            );
          }
          return AnimatedContainer(
            duration: NdMotion.feedback,
            curve: NdMotion.ease,
            width: width,
            height: height ?? size.height,
            padding: insets,
            decoration: decoration,
            child: content,
          );
        },
      ),
    );
  }
}
