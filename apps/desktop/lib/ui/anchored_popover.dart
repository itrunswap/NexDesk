import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'nexdesk_theme.dart';

class AnchoredPopover extends StatefulWidget {
  const AnchoredPopover({
    super.key,
    required this.width,
    required this.anchor,
    required this.panel,
    this.onOpen,
    this.onClose,
  });

  final double width;
  final Widget Function(BuildContext, MenuController) anchor, panel;
  final VoidCallback? onOpen, onClose;

  @override
  State<AnchoredPopover> createState() => _AnchoredPopoverState();
}

class _AnchoredPopoverState extends State<AnchoredPopover> {
  final _menu = MenuController();

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final window = MediaQuery.sizeOf(context);
    return MenuAnchor(
      controller: _menu,
      alignmentOffset: const Offset(0, 6),
      consumeOutsideTap: true,
      onOpen: widget.onOpen,
      onClose: widget.onClose,
      style: MenuStyle(
        backgroundColor: WidgetStatePropertyAll(colors.surface),
        surfaceTintColor: const WidgetStatePropertyAll(Colors.transparent),
        padding: const WidgetStatePropertyAll(EdgeInsets.zero),
        side: WidgetStatePropertyAll(BorderSide(color: colors.outline)),
        elevation: const WidgetStatePropertyAll(12),
        shape: const WidgetStatePropertyAll(
          RoundedRectangleBorder(
            borderRadius: BorderRadius.all(
              Radius.circular(NexDeskTokens.radiusLg),
            ),
          ),
        ),
      ),
      builder: (context, controller, _) => widget.anchor(context, controller),
      menuChildren: [
        ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: math.max(100, window.height - 90),
          ),
          child: SizedBox(
            width: math.min(widget.width, math.max(0, window.width - 24)),
            child: SingleChildScrollView(
              primary: false,
              padding: const EdgeInsets.all(16),
              child: FocusScope(
                autofocus: true,
                onKeyEvent: (_, event) {
                  if (event is KeyDownEvent &&
                      event.logicalKey == LogicalKeyboardKey.escape) {
                    _menu.close();
                    return KeyEventResult.handled;
                  }
                  return KeyEventResult.ignored;
                },
                child: Builder(
                  builder: (context) => widget.panel(context, _menu),
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

class PopoverOption extends StatelessWidget {
  const PopoverOption(
    this.label, {
    super.key,
    required this.onPressed,
    this.selected = false,
  });

  final String label;
  final VoidCallback? onPressed;
  final bool selected;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Semantics(
      selected: selected,
      child: OutlinedButton(
        style: OutlinedButton.styleFrom(
          minimumSize: const Size(0, 36),
          padding: EdgeInsets.symmetric(
            horizontal: 4,
            vertical: label.contains('\n') ? 6 : 0,
          ),
          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          foregroundColor: selected ? colors.primary : colors.onSurface,
          backgroundColor: selected
              ? NexDeskTokens.accentWash(context)
              : colors.surfaceContainer,
          side: BorderSide(
            color: selected ? NexDeskTokens.accentBorder : Colors.transparent,
          ),
        ),
        onPressed: onPressed,
        child: Text(
          label,
          textAlign: TextAlign.center,
          style: const TextStyle(fontSize: 13),
        ),
      ),
    );
  }
}

class PopoverGrid extends StatelessWidget {
  const PopoverGrid({super.key, required this.columns, required this.children});
  final int columns;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    spacing: 7,
    children: [
      for (var first = 0; first < children.length; first += columns)
        Row(
          spacing: 7,
          children: [
            for (var index = first; index < first + columns; index++)
              Expanded(
                child: index < children.length
                    ? children[index]
                    : const SizedBox.shrink(),
              ),
          ],
        ),
    ],
  );
}
