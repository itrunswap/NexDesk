final _deviceId = RegExp(r'^[0-9]{9}$');

/// Formats a display label without changing the ID used to connect or copy.
String formatDeviceId(String value, {bool maskMiddle = false}) {
  if (!_deviceId.hasMatch(value)) return maskMiddle ? '—' : value;
  final middle = maskMiddle ? '***' : value.substring(3, 6);
  return '${value.substring(0, 3)} $middle ${value.substring(6)}';
}
