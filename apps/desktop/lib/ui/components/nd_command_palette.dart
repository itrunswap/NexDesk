import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../theme/nd_theme.dart';
import 'nd_button.dart';
import 'nd_input.dart';
import 'nd_modal.dart';

@immutable
class NdCommand {
  const NdCommand({
    required this.id,
    required this.label,
    required this.icon,
    required this.run,
    this.detail,
    this.keywords = const [],
    this.monoDetail = false,
  });

  final Object id;
  final String label;
  final String? detail;
  final IconData icon;
  final List<String> keywords;
  final bool monoDetail;
  final VoidCallback run;

  bool matches(String query) {
    final text = [label, ?detail, ...keywords].join(' ').toLowerCase();
    return query.split(RegExp(r'\s+')).every(text.contains);
  }
}

class NdCommandPalette extends StatefulWidget {
  const NdCommandPalette({super.key, required this.commands, this.direct});

  final List<NdCommand> commands;
  final NdCommand? Function(String)? direct;

  @override
  State<NdCommandPalette> createState() => _NdCommandPaletteState();
}

class _NdCommandPaletteState extends State<NdCommandPalette> {
  static const _rowHeight = 40.0;
  final _query = TextEditingController();
  final _scroll = ScrollController();
  Object? _selected;
  bool _submitted = false;

  List<NdCommand> get _results {
    final query = _query.text.trim();
    final direct = query.isEmpty ? null : widget.direct?.call(query);
    return [
      ?direct,
      for (final command in widget.commands)
        if (command.id != direct?.id && command.matches(query.toLowerCase()))
          command,
    ];
  }

  int _index(List<NdCommand> items) =>
      items.indexWhere((item) => item.id == _selected).clamp(0, items.length);

  void _move(int offset) {
    final items = _results;
    if (items.isEmpty) return;
    final next = (_index(items) + offset) % items.length;
    setState(() => _selected = items[next].id);
    if (_scroll.hasClients) {
      final position = _scroll.position;
      final top = next * _rowHeight;
      final bottom = top + _rowHeight;
      if (top < position.pixels) {
        _scroll.jumpTo(top);
      } else if (bottom > position.pixels + position.viewportDimension) {
        _scroll.jumpTo(
          (bottom - position.viewportDimension).clamp(
            0,
            position.maxScrollExtent,
          ),
        );
      }
    }
  }

  void _submit() {
    if (_submitted) return;
    final items = _results;
    if (items.isNotEmpty) _dismiss(items[_index(items)]);
  }

  void _dismiss([NdCommand? command]) {
    if (_submitted || !mounted) return;
    _submitted = true;
    Navigator.pop(context, command);
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (event is KeyUpEvent) return KeyEventResult.ignored;
    switch (event.logicalKey) {
      case LogicalKeyboardKey.arrowDown:
        _move(1);
      case LogicalKeyboardKey.arrowUp:
        _move(-1);
      case LogicalKeyboardKey.enter || LogicalKeyboardKey.numpadEnter:
        if (event is KeyDownEvent) _submit();
      case LogicalKeyboardKey.escape:
        if (event is KeyDownEvent) _dismiss();
      default:
        return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  @override
  void dispose() {
    _query.dispose();
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = context.nd;
    final items = _results;
    final selected = _index(items);
    final viewport = (MediaQuery.sizeOf(context).height - 240)
        .clamp(40, 320)
        .toDouble();
    return NdModal(
      title: '命令面板',
      width: 580,
      scrollable: false,
      child: Focus(
        canRequestFocus: false,
        onKeyEvent: _key,
        child: Padding(
          padding: const EdgeInsets.all(NdSpace.md),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: NdSpace.sm,
            children: [
              NdSearchInput(
                key: const ValueKey('nd-command-search'),
                controller: _query,
                autofocus: true,
                hint: '搜索设备、识别码、IP 或命令',
                onChanged: (_) {
                  if (_scroll.hasClients) _scroll.jumpTo(0);
                  setState(() => _selected = null);
                },
                onSubmitted: (_) => _submit(),
              ),
              if (items.isEmpty)
                Padding(
                  padding: const EdgeInsets.all(NdSpace.md),
                  child: Text(
                    '没有匹配的命令或设备。',
                    style: NdTextStyle.body.copyWith(color: p.textSecondary),
                  ),
                )
              else
                Flexible(
                  child: SizedBox(
                    height: (items.length * _rowHeight)
                        .clamp(0, viewport)
                        .toDouble(),
                    child: ListView.builder(
                      controller: _scroll,
                      itemExtent: _rowHeight,
                      itemCount: items.length,
                      itemBuilder: (_, index) {
                        final item = items[index];
                        return Padding(
                          padding: const EdgeInsets.only(bottom: NdSpace.xs),
                          child: NdButton(
                            key: ValueKey(item.id),
                            icon: item.icon,
                            variant: NdButtonVariant.ghost,
                            size: NdButtonSize.lg,
                            expand: true,
                            active: index == selected,
                            onPressed: () => _dismiss(item),
                            trailing: item.detail == null
                                ? null
                                : ConstrainedBox(
                                    constraints: const BoxConstraints(
                                      maxWidth: 160,
                                    ),
                                    child: Text(
                                      item.detail!,
                                      overflow: TextOverflow.ellipsis,
                                      style: NdTextStyle.caption
                                          .merge(
                                            item.monoDetail
                                                ? NdTextStyle.mono
                                                : NdTextStyle.tnum,
                                          )
                                          .copyWith(color: p.textSecondary),
                                    ),
                                  ),
                            child: Text(
                              item.label,
                              overflow: TextOverflow.ellipsis,
                            ),
                          ),
                        );
                      },
                    ),
                  ),
                ),
              Text(
                '↑ ↓ 选择    Enter 执行    Esc 关闭',
                style: NdTextStyle.caption.copyWith(color: p.textSecondary),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
