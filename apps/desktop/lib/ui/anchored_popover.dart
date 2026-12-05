import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'components/nd_button.dart';
import 'theme/nd_theme.dart';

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
    final palette = context.nd;
    final window = MediaQuery.sizeOf(context);
    return MenuAnchor(
      controller: _menu,
      alignmentOffset: const Offset(0, NdSpace.xs),
      consumeOutsideTap: true,
      onOpen: widget.onOpen,
      onClose: widget.onClose,
      style: MenuStyle(
        backgroundColor: WidgetStatePropertyAll(palette.bgElevated),
        surfaceTintColor: const WidgetStatePropertyAll(NexDeskPalette.clear),
        shadowColor: WidgetStatePropertyAll(palette.shadow),
        padding: const WidgetStatePropertyAll(EdgeInsets.zero),
        side: WidgetStatePropertyAll(BorderSide(color: palette.borderStrong)),
        elevation: const WidgetStatePropertyAll(8),
        shape: const WidgetStatePropertyAll(
          RoundedRectangleBorder(
            borderRadius: BorderRadius.all(Radius.circular(NdRadius.md)),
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
            width: math.min(
              widget.width,
              math.max(0, window.width - NdSpace.xxl),
            ),
            child: SingleChildScrollView(
              primary: false,
              padding: const EdgeInsets.all(NdSpace.lg),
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
    return NdButton(
      active: selected,
      size: NdButtonSize.lg,
      onPressed: onPressed,
      child: Text(label, textAlign: TextAlign.center, style: NdTextStyle.tnum),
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
    spacing: NdSpace.sm,
    children: [
      for (var first = 0; first < children.length; first += columns)
        Row(
          spacing: NdSpace.sm,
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
