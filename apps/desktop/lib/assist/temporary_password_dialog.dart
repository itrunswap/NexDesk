import 'package:flutter/material.dart';

Future<(bool, String)?> askTemporaryPassword(BuildContext context) =>
    showDialog<(bool, String)>(
      context: context,
      builder: (_) => const _TemporaryPasswordDialog(),
    );

class _TemporaryPasswordDialog extends StatefulWidget {
  const _TemporaryPasswordDialog();

  @override
  State<_TemporaryPasswordDialog> createState() =>
      _TemporaryPasswordDialogState();
}

class _TemporaryPasswordDialogState extends State<_TemporaryPasswordDialog> {
  final _password = TextEditingController();
  bool _directory = true;

  @override
  void dispose() {
    _password.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: const Text('设置临时密码'),
    content: SizedBox(
      width: 320,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          DropdownButton<bool>(
            value: _directory,
            items: const [
              DropdownMenuItem(value: true, child: Text('设备 ID')),
              DropdownMenuItem(value: false, child: Text('局域网直连')),
            ],
            onChanged: (value) => setState(() => _directory = value ?? true),
          ),
          TextField(
            controller: _password,
            obscureText: true,
            maxLength: 6,
            autocorrect: false,
            enableSuggestions: false,
            decoration: const InputDecoration(hintText: '输入 6 位英文字母或数字'),
            onChanged: (_) => setState(() {}),
          ),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      FilledButton(
        onPressed: RegExp(r'^[A-Za-z0-9]{6}$').hasMatch(_password.text)
            ? () => Navigator.pop(context, (_directory, _password.text))
            : null,
        child: const Text('保存'),
      ),
    ],
  );
}
