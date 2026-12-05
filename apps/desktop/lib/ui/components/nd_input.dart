import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../theme/nd_theme.dart';
import 'nd_icons.dart';
import 'nd_tappable.dart';

part 'nd_select.dart';

class NdInput extends StatefulWidget {
  const NdInput({
    super.key,
    required this.controller,
    this.fieldKey,
    this.focusNode,
    this.label,
    this.hint,
    this.errorText,
    this.prefixIcon,
    this.prefixGlyph,
    this.suffix,
    this.mono = false,
    this.enabled = true,
    this.autofocus = false,
    this.obscureText = false,
    this.autocorrect = true,
    this.enableSuggestions = true,
    this.inputFormatters,
    this.lines = 1,
    this.height = 32,
    this.keyboardType,
    this.textInputAction,
    this.onChanged,
    this.onSubmitted,
  });

  final TextEditingController controller;
  final Key? fieldKey;
  final FocusNode? focusNode;
  final String? label, hint, errorText;
  final IconData? prefixIcon;
  final NdGlyph? prefixGlyph;
  final Widget? suffix;
  final bool mono,
      enabled,
      autofocus,
      obscureText,
      autocorrect,
      enableSuggestions;
  final List<TextInputFormatter>? inputFormatters;
  final int lines;
  final double height;
  final TextInputType? keyboardType;
  final TextInputAction? textInputAction;
  final ValueChanged<String>? onChanged, onSubmitted;

  @override
  State<NdInput> createState() => _NdInputState();
}

class _NdInputState extends State<NdInput> {
  final _ownedFocus = FocusNode();
  bool _hovered = false;

  @override
  void dispose() {
    _ownedFocus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final focus = widget.focusNode ?? _ownedFocus;
    return _FieldLayout(
      label: widget.label,
      error: widget.errorText,
      enabled: widget.enabled,
      child: TextFieldTapRegion(
        child: MouseRegion(
          cursor: widget.enabled
              ? SystemMouseCursors.text
              : SystemMouseCursors.forbidden,
          onEnter: (_) => setState(() => _hovered = true),
          onExit: (_) => setState(() => _hovered = false),
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            excludeFromSemantics: true,
            onTap: widget.enabled ? focus.requestFocus : null,
            child: ListenableBuilder(
              listenable: focus,
              child: _editor(p, focus),
              builder: (_, child) => _FieldSurface(
                focused: widget.enabled && focus.hasFocus,
                hovered: widget.enabled && _hovered,
                hasError: widget.errorText != null,
                height: widget.lines == 1
                    ? widget.height
                    : widget.lines * 20 + 2 * NdSpace.sm,
                multiline: widget.lines > 1,
                child: child!,
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _editor(NexDeskPalette p, FocusNode focus) => Row(
    spacing: NdSpace.sm,
    children: [
      if (widget.prefixGlyph case final glyph?)
        NdIcon(glyph, size: 16, color: p.textSecondary)
      else if (widget.prefixIcon case final icon?)
        Icon(icon, size: 16, color: p.textSecondary),
      Expanded(
        child: Semantics(
          label: widget.label,
          child: TextField(
            key: widget.fieldKey,
            controller: widget.controller,
            focusNode: focus,
            enabled: widget.enabled,
            autofocus: widget.autofocus,
            obscureText: widget.obscureText,
            expands: widget.lines > 1,
            maxLines: widget.lines > 1 ? null : 1,
            textAlignVertical: widget.lines > 1 ? TextAlignVertical.top : null,
            autocorrect: widget.autocorrect,
            enableSuggestions: widget.enableSuggestions,
            inputFormatters: widget.inputFormatters,
            keyboardType: widget.keyboardType,
            textInputAction: widget.textInputAction,
            onChanged: widget.onChanged,
            onSubmitted: widget.onSubmitted,
            mouseCursor: widget.enabled
                ? SystemMouseCursors.text
                : SystemMouseCursors.forbidden,
            style: NdTextStyle.body
                .merge(widget.mono ? NdTextStyle.mono : NdTextStyle.tnum)
                .copyWith(color: p.text),
            decoration: InputDecoration(
              hintText: widget.hint,
              hintStyle: NdTextStyle.body.copyWith(color: p.textSecondary),
              filled: false,
              contentPadding: EdgeInsets.zero,
              border: InputBorder.none,
              enabledBorder: InputBorder.none,
              disabledBorder: InputBorder.none,
              focusedBorder: InputBorder.none,
              isDense: true,
              isCollapsed: true,
            ),
          ),
        ),
      ),
      ?widget.suffix,
    ],
  );
}

class NdSearchInput extends StatelessWidget {
  const NdSearchInput({
    super.key,
    required this.controller,
    this.hint = '搜索',
    this.autofocus = false,
    this.focusNode,
    this.suffix,
    this.onChanged,
    this.onSubmitted,
  });

  final TextEditingController controller;
  final FocusNode? focusNode;
  final String hint;
  final bool autofocus;
  final Widget? suffix;
  final ValueChanged<String>? onChanged, onSubmitted;

  @override
  Widget build(BuildContext context) => NdInput(
    controller: controller,
    prefixGlyph: NdGlyph.search,
    hint: hint,
    autofocus: autofocus,
    focusNode: focusNode,
    suffix: suffix,
    onChanged: onChanged,
    onSubmitted: onSubmitted,
  );
}

class _FieldLayout extends StatelessWidget {
  const _FieldLayout({
    required this.label,
    required this.error,
    required this.enabled,
    required this.child,
  });

  final String? label, error;
  final bool enabled;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return Opacity(
      opacity: enabled ? 1 : .42,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        spacing: NdSpace.xs,
        children: [
          if (label != null)
            Text(
              label!,
              style: NdTextStyle.caption.copyWith(color: p.textSecondary),
            ),
          child,
          if (error != null)
            Semantics(
              liveRegion: true,
              child: Text(
                error!,
                style: NdTextStyle.caption.copyWith(color: p.dangerText),
              ),
            ),
        ],
      ),
    );
  }
}

class _FieldSurface extends StatelessWidget {
  const _FieldSurface({
    required this.focused,
    required this.hovered,
    required this.hasError,
    required this.child,
    this.height = 32,
    this.multiline = false,
  });

  final bool focused, hovered, hasError, multiline;
  final double height;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    return AnimatedContainer(
      duration: NdMotion.feedback,
      curve: NdMotion.ease,
      height: height,
      alignment: Alignment.centerLeft,
      padding: EdgeInsets.symmetric(
        horizontal: NdSpace.sm,
        vertical: multiline ? NdSpace.sm : 0,
      ),
      decoration: BoxDecoration(
        color: hovered ? Color.alphaBlend(p.bgHover, p.bgSubtle) : p.bgSubtle,
        borderRadius: BorderRadius.circular(NdRadius.md),
        border: Border.all(
          color: focused
              ? p.borderFocus
              : hasError
              ? p.danger
              : p.isDark
              ? p.border
              : NexDeskPalette.clear,
          strokeAlign: BorderSide.strokeAlignOutside,
        ),
      ),
      child: child,
    );
  }
}
