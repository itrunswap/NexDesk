import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/device_id.dart';
import '../connection/password_policy.dart';
import '../connection/session_permissions.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';

final class ConnectionPassword {
  const ConnectionPassword({
    required this.code,
    required this.control,
    required this.remember,
    required this.stored,
    required this.capabilities,
    this.deviceAuthorization = false,
    this.security = false,
  });

  factory ConnectionPassword.request({
    required DesktopPermissions permissions,
    required bool offersCollaboration,
    String code = '',
    bool remember = false,
    bool stored = false,
    bool security = false,
  }) => ConnectionPassword(
    code: stored ? '' : code,
    control: permissions.outgoing.control,
    remember: remember || stored,
    stored: stored,
    security: !stored && (security || !isTemporaryPassword(code)),
    capabilities: offersCollaboration
        ? permissions.outgoing.effectiveCapabilities
        : 0,
    deviceAuthorization: offersCollaboration && permissions.deviceAuthorization,
  );

  final String code;
  final bool control, remember, stored;
  final bool deviceAuthorization;
  final bool security;
  final int capabilities;
}

Future<ConnectionPassword?> askConnectionPassword(
  BuildContext context, {
  required String target,
  required bool saved,
  required bool offersCollaboration,
  bool allowRemember = true,
  DesktopPermissions permissions = const DesktopPermissions(),
}) => NdModal.show<ConnectionPassword>(
  context,
  builder: (_) => _PasswordDialog(
    target: target,
    saved: saved && allowRemember,
    allowRemember: allowRemember,
    offersCollaboration: offersCollaboration,
    permissions: permissions,
  ),
);

class _PasswordDialog extends StatefulWidget {
  const _PasswordDialog({
    required this.target,
    required this.saved,
    required this.offersCollaboration,
    required this.allowRemember,
    required this.permissions,
  });

  final String target;
  final bool saved, offersCollaboration, allowRemember;
  final DesktopPermissions permissions;

  @override
  State<_PasswordDialog> createState() => _PasswordDialogState();
}

class _PasswordDialogState extends State<_PasswordDialog> {
  final _code = TextEditingController();
  final _focus = FocusNode();
  late bool _stored = widget.saved;
  late bool _remember = widget.saved;
  bool _obscure = true;
  bool _security = false;
  bool get _valid => _stored || isSecurityPassword(_code.text);

  void _submit() {
    if (!_valid) return;
    Navigator.pop(
      context,
      ConnectionPassword.request(
        permissions: widget.permissions,
        offersCollaboration: widget.offersCollaboration,
        code: _code.text,
        remember: widget.allowRemember && _remember,
        stored: _stored,
        security: _security,
      ),
    );
  }

  @override
  void dispose() {
    _code.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => NdModal(
    title: '输入连接密码',
    width: 400,
    actions: [
      NdButton(
        variant: NdButtonVariant.ghost,
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      NdButton(
        variant: NdButtonVariant.primary,
        onPressed: _valid ? _submit : null,
        child: const Text('确认连接'),
      ),
    ],
    child: SizedBox(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            formatDeviceId(widget.target),
            style: NdTextStyle.caption.merge(NdTextStyle.tnum),
          ),
          const SizedBox(height: NdSpace.md),
          if (_stored)
            Wrap(
              spacing: NdSpace.sm,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                const Text('使用已保存的密码'),
                NdButton(
                  variant: NdButtonVariant.ghost,
                  onPressed: () {
                    setState(() => _stored = false);
                    _focus.requestFocus();
                  },
                  child: const Text('重新输入'),
                ),
              ],
            ),
          if (!_stored) ...[
            NdInput(
              fieldKey: const ValueKey('connection-password'),
              controller: _code,
              focusNode: _focus,
              autofocus: true,
              obscureText: _obscure,
              textInputAction: TextInputAction.go,
              autocorrect: false,
              enableSuggestions: false,
              inputFormatters: [LengthLimitingTextInputFormatter(24)],
              label: '临时密码或安全密码',
              mono: true,
              suffix: NdIconButton(
                size: NdButtonSize.sm,
                tooltip: _obscure ? '显示输入的密码' : '隐藏输入的密码',
                onPressed: () {
                  setState(() => _obscure = !_obscure);
                  _focus.requestFocus();
                },
                icon: _obscure
                    ? Icons.visibility_outlined
                    : Icons.visibility_off_outlined,
              ),
              onChanged: (_) => setState(() {}),
              onSubmitted: (_) => _submit(),
            ),
            if (isTemporaryPassword(_code.text))
              SecurityPasswordChoice(
                value: _security,
                onChanged: (value) => setState(() => _security = value),
              ),
            if (widget.allowRemember)
              NdCheckbox(
                label: '记住密码',
                value: _remember,
                onChanged: (value) => setState(() => _remember = value),
              ),
            if (widget.saved)
              Align(
                alignment: Alignment.centerLeft,
                child: NdButton(
                  variant: NdButtonVariant.ghost,
                  onPressed: () => setState(() => _stored = true),
                  child: const Text('改用已保存的密码'),
                ),
              ),
          ],
          Text(
            widget.permissions.outgoing.control ? '将请求远程控制' : '将请求观看桌面',
            style: Theme.of(context).textTheme.bodySmall,
          ),
        ],
      ),
    ),
  );
}

class SecurityPasswordChoice extends StatelessWidget {
  const SecurityPasswordChoice({
    super.key,
    required this.value,
    required this.onChanged,
  });

  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) => Align(
    alignment: Alignment.centerLeft,
    child: Semantics(
      toggled: value,
      child: NdButton(
        size: NdButtonSize.sm,
        active: value,
        icon: value ? Icons.check : Icons.lock_outline,
        onPressed: onChanged == null ? null : () => onChanged!(!value),
        child: const Text('用安全密码验证'),
      ),
    ),
  );
}
