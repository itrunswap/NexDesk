import 'dart:io' show InternetAddress;

import 'package:flutter/foundation.dart';

import '../lan/native_desktop.dart';

enum RecentAction { rename, group, presence, disconnect, forget, remove }

typedef SessionTarget = (String? origin, String address, int port);

SessionTarget sessionTarget(String? origin, String address, int port) {
  if (origin != null) return (origin, address, 0);
  final ip = InternetAddress.tryParse(address.trim());
  if (ip == null) return (null, address, port);
  var bytes = ip.rawAddress;
  if (bytes.length == 16 &&
      bytes.take(10).every((value) => value == 0) &&
      bytes[10] == 255 &&
      bytes[11] == 255) {
    bytes = bytes.sublist(12);
  }
  return (null, InternetAddress.fromRawAddress(bytes).address, port);
}

SessionTarget recentTarget(RecentDevice device) =>
    sessionTarget(device.origin, device.address, device.port);

final class DeviceHistory extends ChangeNotifier {
  DeviceHistory(this._native);

  final NativeDesktop? _native;
  List<RecentDevice> _devices = const [];
  final _presence = <SessionTarget, String>{};
  final _checking = <SessionTarget>{};
  int _loadGeneration = 0;
  bool _disposed = false, _refreshing = false;

  List<RecentDevice> get devices => _devices;
  bool get refreshing => _refreshing;
  bool get hasPresence => _presence.isNotEmpty;
  String? presence(RecentDevice device) => _presence[recentTarget(device)];

  bool remembered(SessionTarget target) => _devices.any(
    (device) => device.remembered && recentTarget(device) == target,
  );

  Future<void> load() async {
    final native = _native;
    if (_disposed || native == null) return;
    final generation = ++_loadGeneration;
    try {
      final result = await Future.wait([
        native.local({'operation': 'recent'}),
        if (native.supportsDirectory)
          native.local({'operation': 'directory_recent'}),
      ]);
      if (_disposed || generation != _loadGeneration) return;
      _devices = List.unmodifiable(
        [
          ...((result.first as List).whereType<Map>().map(
            RecentDevice.fromJson,
          )),
          if (result.length == 2)
            ...((result[1] as List).whereType<Map>().map(
              RecentDevice.fromDirectory,
            )),
        ]..sort(
          (left, right) =>
              (right.connectedAt ?? 0).compareTo(left.connectedAt ?? 0),
        ),
      );
      final targets = _devices.map(recentTarget).toSet();
      _presence.removeWhere((target, _) => !targets.contains(target));
      notifyListeners();
    } on StateError {
      // Existing records remain available if a refresh briefly fails.
    }
  }

  Future<void> refresh() async {
    if (_disposed || _native == null || _refreshing) return;
    _refreshing = true;
    notifyListeners();
    try {
      await load();
      for (final device
          in _devices.where((item) => item.origin != null).take(12)) {
        if (_disposed) return;
        await checkPresence(device);
      }
    } finally {
      _refreshing = false;
      if (!_disposed) notifyListeners();
    }
  }

  Future<void> checkPresence(RecentDevice device) async {
    final native = _native;
    final origin = device.origin;
    final target = recentTarget(device);
    if (_disposed ||
        native == null ||
        origin == null ||
        !_checking.add(target)) {
      return;
    }
    var status = '查询失败';
    try {
      final response = await native.local({
        'operation': 'directory_presence',
        'origin': origin,
        'device': device.address,
      });
      status = switch (response is Map ? response['online'] : null) {
        true => '上次查询在线',
        false => '上次查询离线',
        _ => '查询失败',
      };
    } on StateError {
      // Retain the previous successful status during a temporary directory failure.
    } finally {
      _checking.remove(target);
    }
    if (_disposed || !_devices.any((item) => recentTarget(item) == target)) {
      return;
    }
    final previous = _presence[target];
    if (previous == status || (previous != null && status == '查询失败')) return;
    _presence[target] = status;
    notifyListeners();
  }

  Future<void> update(
    RecentDevice device,
    RecentAction action, {
    String? value,
  }) async {
    final native = _native;
    if (_disposed || native == null) return;
    final origin = device.origin;
    final target = origin == null
        ? {'endpoint': device.endpoint}
        : {'origin': origin, 'device': device.address};
    final prefix = origin == null ? '' : 'directory_';
    final operation = switch (action) {
      RecentAction.rename => {
        'operation': '${prefix}rename',
        ...target,
        'label': value,
      },
      RecentAction.group => {
        'operation': 'recent_group',
        'origin': origin,
        'target': origin == null ? device.endpoint : device.address,
        'name': value,
      },
      RecentAction.forget || RecentAction.remove => {
        'operation': '${prefix}forget',
        ...target,
        'remove_recent': action == RecentAction.remove,
      },
      _ => throw ArgumentError.value(action),
    };
    await native.local(operation);
    await load();
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}
