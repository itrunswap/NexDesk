import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/directory_origin.dart';
import '../session/session_display_controller.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';

List<String>? sessionTerminalArguments(SessionDisplayController session) {
  final target = session.launch;
  final origin = normalizeDirectoryOrigin(target.origin ?? '');
  if (!session.displayAvailable ||
      origin == null ||
      !RegExp(r'^\d{9}$').hasMatch(target.address)) {
    return null;
  }
  final pin = (session.info.identity ?? target.identity)?.trim();
  if (pin != null && !RegExp(r'^[A-Za-z0-9_-]{43}$').hasMatch(pin)) {
    return null;
  }
  return [
    'shell',
    origin,
    target.address,
    if (pin != null) ...['--pin', pin],
  ];
}

String _posixQuote(String arg) => "'${arg.replaceAll("'", "'\\''")}'";

Future<void> showSessionTerminal(
  BuildContext context,
  List<String> args,
) async {
  final suffix = Platform.isWindows ? '.exe' : '';
  final directory = File(Platform.resolvedExecutable).parent.path;
  final separator = Platform.pathSeparator;
  final current = File('$directory${separator}twinsill-cli$suffix');
  final cli = await current.exists()
      ? current
      : File('$directory${separator}nexdesk-cli$suffix');
  final bundled = await cli.exists();
  if (!context.mounted) return;
  final program = bundled ? cli.path : 'twinsill-cli$suffix';
  final command = Platform.isWindows
      ? [
          program,
          ...args,
        ].map((arg) => "'${arg.replaceAll("'", "''")}'").join(' ')
      : [program, ...args].map(_posixQuote).join(' ');

  await NdModal.show<void>(
    context,
    builder: (dialog) => NdModal(
      title: '远程终端',
      actions: [
        NdButton(
          onPressed: () async {
            final notice = NdToastOverlay.notifier(dialog);
            try {
              await Clipboard.setData(
                ClipboardData(
                  text: Platform.isWindows ? '& $command' : command,
                ),
              );
              notice('终端命令已复制。');
            } on PlatformException {
              notice('系统无法访问剪贴板。');
            }
          },
          icon: Icons.copy_outlined,
          child: const Text('复制命令'),
        ),
        if (bundled)
          NdButton(
            variant: NdButtonVariant.accent,
            onPressed: () async {
              final notice = NdToastOverlay.notifier(dialog);
              if (await _launchTerminal(cli.path, args)) {
                if (dialog.mounted) Navigator.pop(dialog);
              } else {
                notice('无法打开系统终端，可复制命令后手动运行。');
              }
            },
            child: const Text('打开系统终端'),
          ),
      ],
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.md,
        children: [
          const Text('终端通过设备 ID 单独建立会话。被控端须启用远程终端，并批准本次请求。'),
          NdCard(
            child: SelectableText(
              Platform.isWindows ? '& $command' : command,
              style: NdTextStyle.mono,
            ),
          ),
        ],
      ),
    ),
  );
}

Future<bool> _launchTerminal(String cli, List<String> args) async {
  try {
    if (Platform.isMacOS) {
      final command = [cli, ...args].map(_posixQuote).join(' ');
      final result = await Process.run('/usr/bin/osascript', [
        '-e',
        'on run argv',
        '-e',
        'tell application "Terminal" to do script (item 1 of argv)',
        '-e',
        'end run',
        command,
      ]);
      return result.exitCode == 0;
    }
    if (!Platform.isWindows && !Platform.isLinux) return false;
    // Windows Terminal treats semicolons in arguments as command separators.
    if (Platform.isWindows && cli.contains(';')) return false;
    await Process.start(Platform.isWindows ? 'wt.exe' : 'x-terminal-emulator', [
      if (Platform.isWindows) 'new-tab' else '-e',
      cli,
      ...args,
    ], mode: ProcessStartMode.detached);
    return true;
  } on ProcessException {
    return false;
  }
}
