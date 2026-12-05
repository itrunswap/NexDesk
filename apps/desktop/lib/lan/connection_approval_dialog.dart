import 'package:flutter/material.dart';

import '../connection/session_permissions.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'host_controller.dart';
import 'native_collaboration.dart' show CollaborationCapability;

class ConnectionApprovalDialog extends StatefulWidget {
  const ConnectionApprovalDialog({
    super.key,
    required this.request,
    required this.onDecision,
  });

  final HostRequest request;
  final void Function(String decision, int capabilities, bool remember)
  onDecision;

  @override
  State<ConnectionApprovalDialog> createState() =>
      _ConnectionApprovalDialogState();
}

class _ConnectionApprovalDialogState extends State<ConnectionApprovalDialog> {
  static const _shell = 64;
  bool _remember = false;

  @override
  Widget build(BuildContext context) {
    final request = widget.request;
    final decide = widget.onDecision;
    if (request.capabilities & _shell != 0) {
      return NdModal(
        title: '允许远程 Shell？',
        closable: false,
        actions: [
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => decide('deny', 0, false),
            child: const Text('拒绝'),
          ),
          NdButton(
            variant: NdButtonVariant.primary,
            onPressed: () => decide('view', _shell, false),
            child: const Text('允许 Shell'),
          ),
        ],
        child: Text('${request.peer} 请求以当前系统账号运行命令。此授权仅用于本次连接。'),
      );
    }
    final permissions = SessionPermissions(
      control: request.canControl,
      capabilities: request.capabilities & SessionPermissions.full.capabilities,
    );
    final audio =
        permissions.effectiveCapabilities & CollaborationCapability.audio.bit;
    final canLimit =
        request.canControl || permissions.effectiveCapabilities != audio;
    final scope = request.displays ? '本机显示器' : '当前共享画面';
    return NdModal(
      title: request.canControl ? '允许远程控制？' : '允许远程观看？',
      width: 400,
      closable: false,
      actions: [
        NdButton(
          variant: NdButtonVariant.ghost,
          onPressed: () => decide('deny', 0, false),
          child: const Text('拒绝'),
        ),
        if (canLimit)
          NdButton(
            onPressed: () => decide('view', audio, _remember),
            child: const Text('仅观看'),
          ),
        NdButton(
          variant: NdButtonVariant.primary,
          onPressed: () => decide(
            request.canControl ? 'control' : 'view',
            permissions.effectiveCapabilities,
            _remember,
          ),
          child: Text(
            request.canControl
                ? '允许控制'
                : canLimit
                ? '允许连接'
                : '允许观看',
          ),
        ),
      ],
      child: SizedBox(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text('${request.peer} 请求连接$scope。'),
            const SizedBox(height: NdSpace.sm),
            Text(
              permissions.summary,
              style: Theme.of(context).textTheme.bodySmall,
            ),
            if (request.controlNotice case final notice?) ...[
              const SizedBox(height: NdSpace.sm),
              Text(notice, style: Theme.of(context).textTheme.bodySmall),
            ],
            if (request.controller != null)
              NdCheckbox(
                label: '信任此设备 30 天',
                subtitle: '下次按本次批准的权限免确认。',
                value: _remember,
                onChanged: (value) => setState(() => _remember = value),
              ),
          ],
        ),
      ),
    );
  }
}
