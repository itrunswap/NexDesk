import 'package:flutter/material.dart';

import '../connection/password_policy.dart';
import '../lan/host_controller.dart';

Future<void> _changeMode(
  BuildContext context,
  HostController? host,
  bool directory,
  ConnectionPasswordMode mode, {
  bool edit = false,
}) async {
  if (edit ||
      mode != ConnectionPasswordMode.temporary &&
          host?.hasSecurityPassword(directory) != true) {
    await showDialog<void>(
      context: context,
      builder: (_) => SecurityPasswordDialog(
        directory: directory,
        onSave: host?.canConfigurePassword == true
            ? (password) =>
                  host!.configurePassword(directory, mode, password: password)
            : null,
      ),
    );
    return;
  }
  if (host == null ||
      !host.canConfigurePassword ||
      host.passwordMode(directory) == mode) {
    return;
  }
  final issue = await host.configurePassword(directory, mode);
  if (context.mounted) {
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text(issue ?? '连接模式已更新。')));
  }
}

class SecurityPasswordDialog extends StatefulWidget {
  const SecurityPasswordDialog({
    super.key,
    required this.directory,
    required this.onSave,
  });

  final bool directory;
  final Future<String?> Function(String)? onSave;

  @override
  State<SecurityPasswordDialog> createState() => _SecurityPasswordDialogState();
}

class _SecurityPasswordDialogState extends State<SecurityPasswordDialog> {
  final _password = TextEditingController();
  final _confirmation = TextEditingController();
  String? _issue;
  bool _saving = false;

  bool get _valid =>
      widget.onSave != null &&
      !_saving &&
      isSecurityPassword(_password.text) &&
      _password.text == _confirmation.text;

  Future<void> _save() async {
    if (!_valid) return;
    setState(() {
      _saving = true;
      _issue = null;
    });
    final issue = await widget.onSave!(_password.text);
    if (!mounted) return;
    if (issue == null) {
      Navigator.pop(context);
      return;
    }
    setState(() {
      _saving = false;
      _issue = issue;
    });
  }

  @override
  void dispose() {
    _password.dispose();
    _confirmation.dispose();
    super.dispose();
  }

  Widget _field(
    TextEditingController field,
    String label, {
    bool confirm = false,
  }) => TextField(
    controller: field,
    enabled: widget.onSave != null && !_saving,
    autofocus: !confirm,
    obscureText: true,
    maxLength: 24,
    autocorrect: false,
    enableSuggestions: false,
    textInputAction: confirm ? TextInputAction.done : TextInputAction.next,
    onChanged: (_) => setState(() => _issue = null),
    onSubmitted: confirm ? (_) => _save() : null,
    decoration: InputDecoration(labelText: label, counterText: ''),
  );

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !_saving,
    child: AlertDialog(
      title: const Text('修改安全密码'),
      scrollable: true,
      content: SizedBox(
        width: 370,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 12,
          children: [
            Text(widget.directory ? '设备 ID · 安全密码' : '局域网直连 · 安全密码'),
            Text(
              widget.onSave == null
                  ? '本机接收程序暂不可用。'
                  : '输入 6 至 24 位英文字母、数字或符号。安全凭据保存在系统凭据库。',
            ),
            _field(_password, '新安全密码'),
            _field(_confirmation, '确认安全密码', confirm: true),
            if (_issue case final issue?)
              Text(
                issue,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              )
            else if (_confirmation.text.isNotEmpty &&
                _confirmation.text != _password.text)
              const Text('两次输入的密码不一致。'),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: _saving ? null : () => Navigator.pop(context),
          child: const Text('关闭'),
        ),
        FilledButton(
          onPressed: _valid ? _save : null,
          child: Text(_saving ? '正在保存…' : '保存'),
        ),
      ],
    ),
  );
}

class ConnectionModeMenu extends StatelessWidget {
  const ConnectionModeMenu({super.key, this.host, required this.directory});

  final HostController? host;
  final bool directory;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final current =
        host?.passwordMode(directory) ?? ConnectionPasswordMode.temporary;
    return MenuAnchor(
      style: MenuStyle(
        backgroundColor: WidgetStatePropertyAll(colors.surface),
        surfaceTintColor: const WidgetStatePropertyAll(Colors.transparent),
        side: WidgetStatePropertyAll(BorderSide(color: colors.outline)),
        shape: WidgetStatePropertyAll(
          RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
        ),
        padding: const WidgetStatePropertyAll(EdgeInsets.all(6)),
      ),
      builder: (context, controller, child) => TextButton(
        onPressed: () =>
            controller.isOpen ? controller.close() : controller.open(),
        style: TextButton.styleFrom(
          minimumSize: const Size(0, 28),
          padding: const EdgeInsets.symmetric(horizontal: 4),
          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          alignment: Alignment.centerLeft,
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Flexible(
              child: Text(
                '连接模式-${current.shortLabel}',
                overflow: TextOverflow.ellipsis,
                style: Theme.of(context).textTheme.labelMedium,
              ),
            ),
            const Icon(Icons.expand_more, size: 16),
          ],
        ),
      ),
      menuChildren: [
        for (final mode in ConnectionPasswordMode.values)
          MenuItemButton(
            onPressed: () => _changeMode(context, host, directory, mode),
            leadingIcon: Icon(
              current == mode ? Icons.check : Icons.lock_outline,
              size: 16,
              color: colors.primary,
            ),
            child: Text(mode.label),
          ),
        const Divider(height: 8),
        MenuItemButton(
          leadingIcon: const Icon(Icons.key_outlined, size: 16),
          onPressed: () =>
              _changeMode(context, host, directory, current, edit: true),
          child: const Text('修改安全密码'),
        ),
      ],
    );
  }
}
