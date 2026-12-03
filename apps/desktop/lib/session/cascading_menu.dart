import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../ui/nexdesk_theme.dart';
import '../ui/workspace_widgets.dart';

MenuStyle _panel(BuildContext context, double width, {double? maxHeight}) {
  final colors = Theme.of(context).colorScheme;
  final viewport = MediaQuery.sizeOf(context);
  final w = math.min(width, math.max(1.0, viewport.width - 16));
  return MenuStyle(
    backgroundColor: WidgetStatePropertyAll(colors.surface),
    surfaceTintColor: const WidgetStatePropertyAll(Colors.transparent),
    shadowColor: const WidgetStatePropertyAll(Color(0x44241A0A)),
    elevation: const WidgetStatePropertyAll(8),
    // A fixed width with an infinite height gets clamped to the full height
    // limit by MenuAnchor. Constrain only the width so short menus wrap content.
    minimumSize: WidgetStatePropertyAll(Size(w, 0)),
    visualDensity: VisualDensity.standard,
    maximumSize: WidgetStatePropertyAll(
      Size(
        w,
        math.min(
          maxHeight ?? double.infinity,
          math.max(1, viewport.height - 16),
        ),
      ),
    ),
    padding: const WidgetStatePropertyAll(EdgeInsets.all(6)),
    shape: WidgetStatePropertyAll(
      RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(16),
        side: BorderSide(color: colors.outline),
      ),
    ),
  );
}

ButtonStyle _row(
  BuildContext context, {
  bool selected = false,
  bool danger = false,
}) {
  final c = Theme.of(context).colorScheme;
  return ButtonStyle(
    minimumSize: const WidgetStatePropertyAll(Size(0, 34)),
    padding: const WidgetStatePropertyAll(
      EdgeInsets.symmetric(horizontal: 9, vertical: 3),
    ),
    tapTargetSize: MaterialTapTargetSize.shrinkWrap,
    visualDensity: VisualDensity.standard,
    textStyle: const WidgetStatePropertyAll(TextStyle(fontSize: 13)),
    shape: WidgetStatePropertyAll(
      RoundedRectangleBorder(borderRadius: BorderRadius.circular(8)),
    ),
    foregroundColor: WidgetStateProperty.resolveWith(
      (s) => s.contains(WidgetState.disabled)
          ? c.onSurfaceVariant.withValues(alpha: .65)
          : danger
          ? c.error
          : selected || s.contains(WidgetState.hovered)
          ? c.primary
          : c.onSurface,
    ),
    backgroundColor: WidgetStatePropertyAll(
      selected ? NexDeskTokens.accentWash(context) : Colors.transparent,
    ),
    overlayColor: WidgetStatePropertyAll(c.primary.withValues(alpha: .08)),
  );
}

/// Flutter positions and scrolls each branch independently, including on a small window.
class CascadingMenu extends StatefulWidget {
  const CascadingMenu({
    super.key,
    required this.anchor,
    required this.items,
    required this.onOpenChanged,
    this.controller,
    this.width = 252,
    this.maxHeight,
    this.alignmentOffset = Offset.zero,
  });
  final Widget Function(MenuController) anchor;
  final List<Widget> items;
  final ValueChanged<bool> onOpenChanged;
  final double width;
  final double? maxHeight;
  final Offset alignmentOffset;
  final MenuController? controller;
  @override
  State<CascadingMenu> createState() => _CascadingMenuState();
}

class _CascadingMenuState extends State<CascadingMenu> {
  final _internal = MenuController();
  bool _consumeEscapeUp = false;
  MenuController get _menu => widget.controller ?? _internal;

  @override
  void initState() {
    super.initState();
    FocusManager.instance.addEarlyKeyEventHandler(_escape);
  }

  KeyEventResult _escape(KeyEvent event) {
    if (event.logicalKey != LogicalKeyboardKey.escape) {
      return KeyEventResult.ignored;
    }
    if (event is KeyDownEvent) {
      _consumeEscapeUp = _menu.isOpen;
      if (_consumeEscapeUp) _menu.close();
    }
    // Focus may already be back on the remote surface when the key is released.
    final consume = _consumeEscapeUp;
    if (event is KeyUpEvent) _consumeEscapeUp = false;
    return consume ? KeyEventResult.handled : KeyEventResult.ignored;
  }

  @override
  void dispose() {
    FocusManager.instance.removeEarlyKeyEventHandler(_escape);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => MenuAnchor(
    controller: _menu,
    consumeOutsideTap: true,
    crossAxisUnconstrained: false,
    style: _panel(
      context,
      widget.width,
      maxHeight: widget.maxHeight,
    ).copyWith(alignment: AlignmentDirectional.bottomStart),
    alignmentOffset: widget.alignmentOffset,
    onOpen: () => widget.onOpenChanged(true),
    onClose: () => widget.onOpenChanged(false),
    menuChildren: widget.items,
    builder: (_, menu, _) => widget.anchor(menu),
  );
}

class MenuBranch extends StatelessWidget {
  const MenuBranch(
    this.label,
    this.items, {
    super.key,
    this.icon,
    this.value,
    this.width = 206,
    this.onOpen,
  });
  final String label;
  final String? value;
  final List<Widget> items;
  final IconData? icon;
  final double width;
  final VoidCallback? onOpen;

  @override
  Widget build(BuildContext context) => SubmenuButton(
    style: _row(context),
    menuStyle: _panel(context, width, maxHeight: 440),
    onOpen: onOpen,
    leadingIcon: icon == null ? null : Icon(icon, size: 16),
    // SubmenuButton otherwise draws a second arrow after the trailing widget.
    submenuIcon: const WidgetStatePropertyAll(SizedBox.shrink()),
    trailingIcon: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (value case final current?)
          Text(current, style: Theme.of(context).textTheme.labelSmall),
        const SizedBox(width: 2),
        const Icon(Icons.chevron_right, size: 16),
      ],
    ),
    menuChildren: items,
    child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis),
  );
}

class CascadeItem extends StatelessWidget {
  const CascadeItem(
    this.label, {
    super.key,
    this.onPressed,
    this.icon,
    this.selected,
    this.hint,
    this.danger = false,
    this.toggle,
  });
  final String label;
  final VoidCallback? onPressed;
  final IconData? icon;
  final bool? selected, toggle;
  final String? hint;
  final bool danger;
  @override
  Widget build(BuildContext context) {
    final button = MenuItemButton(
      style: _row(context, selected: selected == true, danger: danger),
      // Flutter ordinarily removes the entire overlay one frame before running
      // the item action. Dispatch in the same frame as dismissal so a nested
      // session menu can start its RPC while its owner is still mounted.
      closeOnActivate: false,
      onPressed: onPressed == null
          ? null
          : () {
              if (!context.mounted) return;
              if (toggle == null) {
                Actions.invoke(context, const DismissIntent());
              }
              onPressed!();
            },
      leadingIcon: selected != null
          ? SizedBox(
              width: 16,
              child: selected! ? const Icon(Icons.check, size: 15) : null,
            )
          : icon == null
          ? null
          : Icon(icon, size: 16),
      trailingIcon: toggle == null
          ? null
          : ExcludeSemantics(
              child: IgnorePointer(
                child: WarmSwitch(
                  label: label,
                  value: toggle!,
                  onChanged: onPressed == null ? null : (_) => onPressed!(),
                ),
              ),
            ),
      child: Text(label, maxLines: 2, overflow: TextOverflow.ellipsis),
    );
    final content = Semantics(
      toggled: toggle,
      selected: selected,
      child: button,
    );
    return hint == null ? content : Tooltip(message: hint, child: content);
  }
}

const menuDivider = Divider(height: 9, indent: 5, endIndent: 5);
