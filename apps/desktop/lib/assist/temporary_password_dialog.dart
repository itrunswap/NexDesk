import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';

Future<(bool, String)?> askTemporaryPassword(BuildContext context) =>
    NdModal.show<(bool, String)>(
      context,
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
  Widget build(BuildContext context) => NdModal(
    title: '设置临时密码',
    width: 360,
    actions: [
      NdButton(
        variant: NdButtonVariant.ghost,
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      NdButton(
        variant: NdButtonVariant.primary,
        onPressed: RegExp(r'^[A-Za-z0-9]{6}$').hasMatch(_password.text)
            ? () => Navigator.pop(context, (_directory, _password.text))
            : null,
        child: const Text('保存'),
      ),
    ],
    child: SizedBox(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.md,
        children: [
          NdSelect<bool>(
            label: '连接类型',
            value: _directory,
            options: const {true: '设备 ID', false: '局域网直连'},
            onChanged: (value) => setState(() => _directory = value ?? true),
          ),
          NdInput(
            controller: _password,
            obscureText: true,
            inputFormatters: [LengthLimitingTextInputFormatter(6)],
            mono: true,
            autocorrect: false,
            enableSuggestions: false,
            hint: '输入 6 位英文字母或数字',
            onChanged: (_) => setState(() {}),
          ),
        ],
      ),
    ),
  );
}
