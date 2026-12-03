import 'package:flutter/material.dart';

import '../lan/file_panel.dart';
import 'wall_controller.dart';
import 'wall_session.dart';

Widget wallIconButton({
  required IconData icon,
  required String label,
  required VoidCallback? onPressed,
}) => IconButton.outlined(
  tooltip: label,
  onPressed: onPressed,
  icon: Icon(icon, size: 17),
  style: IconButton.styleFrom(
    fixedSize: const Size.square(36),
    minimumSize: const Size.square(32),
    padding: EdgeInsets.zero,
    tapTargetSize: MaterialTapTargetSize.shrinkWrap,
    shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(9)),
  ),
);

Future<void> showWallFiles(BuildContext context, WallSession session) async {
  final collaboration = session.collaboration;
  if (collaboration == null || !session.canSendFiles) return;
  session.release();
  await showDialog<void>(
    context: context,
    builder: (_) => FilePanel(
      initialDirectory: session.launch.settings.downloadRoot,
      native: collaboration,
      viewer: session.viewer,
      capabilities: session.grant ?? 0,
    ),
  );
}

Future<void> popOutWallSession(
  BuildContext context,
  WallController wall,
  WallSession session,
) async {
  if (!await wall.popOut(session) && context.mounted) {
    ScaffoldMessenger.of(context)
        .showSnackBar(const SnackBar(content: Text('无法打开独立窗口，会话仍在屏幕墙。')));
  }
}
