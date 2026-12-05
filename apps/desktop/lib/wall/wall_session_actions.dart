import 'package:flutter/material.dart';

import '../lan/file_panel.dart';
import '../ui/components/nd_components.dart';
import 'wall_controller.dart';
import 'wall_session.dart';

Widget wallIconButton({
  required IconData icon,
  required String label,
  required VoidCallback? onPressed,
}) => NdIconButton(tooltip: label, icon: icon, onPressed: onPressed);

Future<void> showWallFiles(BuildContext context, WallSession session) async {
  final collaboration = session.collaboration;
  if (collaboration == null || !session.canSendFiles) return;
  session.release();
  await NdModal.show<void>(
    context,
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
    NdToastOverlay.show(context, '无法打开独立窗口，会话仍在屏幕墙。');
  }
}
