import 'dart:io';

import 'package:flutter/material.dart';

import '../lan/host_controller.dart';
import '../lan/native_desktop.dart';
import '../ui/nexdesk_theme.dart';
import '../ui/workspace_widgets.dart';
import 'device_history.dart';
import 'lan_discovery.dart';

class DevicesPage extends StatelessWidget {
  const DevicesPage({
    super.key,
    required this.host,
    required this.version,
    required this.devices,
    required this.presence,
    required this.isOpen,
    required this.refreshing,
    required this.onRefresh,
    required this.onAdd,
    required this.onConnect,
    required this.onAction,
    this.discovered = const [],
    this.discoveryState = LanDiscoveryState.idle,
  });

  final HostController? host;
  final String? version;
  final List<RecentDevice> devices;
  final List<DiscoveredLanDevice> discovered;
  final LanDiscoveryState discoveryState;
  final String? Function(RecentDevice) presence;
  final bool Function(RecentDevice) isOpen;
  final bool refreshing;
  final VoidCallback? onRefresh;
  final VoidCallback onAdd;
  final ValueChanged<RecentDevice> onConnect;
  final void Function(RecentDevice, RecentAction) onAction;

  bool get _ready =>
      host?.endpoint != null || host?.directoryStatus == 'online';

  @override
  Widget build(BuildContext context) {
    final nearby = {for (final device in discovered) device.target: device};
    final rows = [
      for (final device in devices)
        _row(context, device, nearby: nearby.remove(recentTarget(device))),
      for (final device in nearby.values)
        _row(context, device.asTarget(), nearby: device, temporary: true),
    ];
    final count =
        (_ready ? 1 : 0) +
        {
          for (final device in discovered) device.target,
          for (final device in devices)
            if (isOpen(device) || presence(device) == '上次查询在线')
              recentTarget(device),
        }.length;
    final colors = Theme.of(context).colorScheme;
    return WorkspacePage(
      title: '设备',
      badge: PillBadge(
        '在线 $count / ${rows.length + 1}',
        dot: true,
        color: NexDeskTokens.online(context),
      ),
      actions: Wrap(
        spacing: 8,
        children: [
          OutlinedButton.icon(
            onPressed: refreshing ? null : onRefresh,
            icon: const Icon(Icons.refresh, size: 16),
            label: Text(refreshing ? '刷新中…' : '刷新'),
          ),
          FilledButton.icon(
            onPressed: onAdd,
            icon: const Icon(Icons.add, size: 17),
            label: const Text('连接新设备'),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(2, 0, 2, 10),
            child: Wrap(
              spacing: 10,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text('同一局域网', style: Theme.of(context).textTheme.titleSmall),
                Text(
                  _discoverySummary,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
          ),
          WorkspaceCard(
            padding: const EdgeInsets.symmetric(horizontal: 22, vertical: 10),
            child: LayoutBuilder(
              builder: (context, constraints) => SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: ConstrainedBox(
                  constraints: BoxConstraints(minWidth: constraints.maxWidth),
                  child: DataTable(
                    horizontalMargin: 14,
                    columnSpacing: 27,
                    headingRowHeight: 42,
                    dataRowMinHeight: 55,
                    dataRowMaxHeight: 60,
                    headingTextStyle: Theme.of(context).textTheme.labelMedium,
                    dividerThickness: 1,
                    columns: const [
                      DataColumn(label: Text('名称')),
                      DataColumn(label: Text('状态')),
                      DataColumn(label: Text('系统')),
                      DataColumn(label: Text('版本')),
                      DataColumn(label: Text('最后在线')),
                      DataColumn(
                        label: Text('操作'),
                        columnWidth: IntrinsicColumnWidth(),
                      ),
                    ],
                    rows: [
                      DataRow(
                        cells: [
                          DataCell(
                            _name(
                              context,
                              _localName,
                              local: true,
                              detail: _localAlias,
                            ),
                          ),
                          DataCell(
                            _status(context, _ready ? '在线' : '未接收', _ready),
                          ),
                          DataCell(Text(_system)),
                          DataCell(Text(version ?? '—')),
                          DataCell(Text(_ready ? '当前' : '—')),
                          const DataCell(Text('—')),
                        ],
                      ),
                      ...rows,
                    ],
                  ),
                ),
              ),
            ),
          ),
          const SizedBox(height: 18),
          WorkspaceCard(
            padding: const EdgeInsets.symmetric(horizontal: 22, vertical: 18),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text('正在看这台电脑', style: Theme.of(context).textTheme.labelLarge),
                const SizedBox(height: 12),
                if (host?.peer case final peer?)
                  DecoratedBox(
                    decoration: BoxDecoration(
                      color: colors.surfaceContainer,
                      border: Border.all(color: colors.outlineVariant),
                      borderRadius: BorderRadius.circular(10),
                    ),
                    child: Padding(
                      padding: const EdgeInsets.fromLTRB(13, 4, 8, 4),
                      child: Wrap(
                        crossAxisAlignment: WrapCrossAlignment.center,
                        spacing: 10,
                        children: [
                          const Icon(Icons.visibility_outlined, size: 17),
                          Text(peer, overflow: TextOverflow.ellipsis),
                          PillBadge(host!.incomingById ? '设备 ID' : '局域网'),
                          TextButton(
                            onPressed: host?.revoke,
                            style: TextButton.styleFrom(
                              foregroundColor: colors.error,
                            ),
                            child: const Text('断开'),
                          ),
                        ],
                      ),
                    ),
                  )
                else
                  Text(
                    '当前没有连入的会话。',
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  String get _discoverySummary => switch (discoveryState) {
    LanDiscoveryState.idle || LanDiscoveryState.scanning => '正在查找设备…',
    LanDiscoveryState.noInterface => '本机没有可用的私有 IPv4 网卡',
    LanDiscoveryState.unavailable => '暂时无法查找局域网设备',
    LanDiscoveryState.disabled => '自动发现已关闭',
    LanDiscoveryState.ready when discovered.isEmpty => '暂未发现设备',
    LanDiscoveryState.ready => '发现 ${discovered.length} 台设备',
  };

  String? get _localAlias {
    final current = host;
    if (current == null ||
        current.settings.lanDiscoveryDisabled ||
        current.endpoint == null) {
      return null;
    }
    final address = current.endpoint!.split(':').first;
    final ip = InternetAddress.tryParse(address);
    return ip?.type == InternetAddressType.IPv4 && ip?.isLoopback == false
        ? current.lanDiscoveryLabel
        : null;
  }

  DataRow _row(
    BuildContext context,
    RecentDevice device, {
    DiscoveredLanDevice? nearby,
    bool temporary = false,
  }) {
    final status = presence(device);
    final opened = isOpen(device);
    final online = nearby != null || opened || status == '上次查询在线';
    final label = online
        ? '在线'
        : switch (status) {
            '上次查询离线' => '离线',
            '正在检查…' => '检查中',
            _ => '未知',
          };
    return DataRow(
      key: ValueKey((device.origin, device.endpoint)),
      cells: [
        DataCell(
          _name(
            context,
            nearby != null && device.label == device.endpoint
                ? nearby.label
                : device.label,
            lan: device.origin == null,
            group: device.group,
            detail: nearby?.endpoint,
          ),
        ),
        DataCell(_status(context, label, online)),
        DataCell(Text(nearby?.system ?? '—')),
        DataCell(Text(nearby?.version ?? '—')),
        DataCell(
          Text(nearby == null ? _lastSeen(context, device.connectedAt) : '当前'),
        ),
        DataCell(
          Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              OutlinedButton(
                onPressed: () => onConnect(device),
                child: Text(opened ? '打开' : '连接'),
              ),
              if (!temporary)
                PopupMenuButton<RecentAction>(
                  tooltip: '设备操作',
                  onSelected: (action) => onAction(device, action),
                  itemBuilder: (_) => [
                    const PopupMenuItem(
                      value: RecentAction.rename,
                      child: Text('编辑别名'),
                    ),
                    const PopupMenuItem(
                      value: RecentAction.group,
                      child: Text('修改分组'),
                    ),
                    if (device.origin != null)
                      const PopupMenuItem(
                        value: RecentAction.presence,
                        child: Text('查询在线状态'),
                      ),
                    if (opened)
                      const PopupMenuItem(
                        value: RecentAction.disconnect,
                        child: Text('断开连接'),
                      ),
                    if (device.remembered)
                      const PopupMenuItem(
                        value: RecentAction.forget,
                        child: Text('忘记密码'),
                      ),
                    const PopupMenuItem(
                      value: RecentAction.remove,
                      child: Text('移除设备'),
                    ),
                  ],
                ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _name(
    BuildContext context,
    String label, {
    bool local = false,
    bool lan = false,
    String group = '',
    String? detail,
  }) {
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Icon(
          Icons.desktop_windows_outlined,
          size: 17,
          color: Theme.of(context).colorScheme.onSurfaceVariant,
        ),
        const SizedBox(width: 9),
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 170),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                label,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
              if (detail != null)
                Text(
                  detail,
                  overflow: TextOverflow.ellipsis,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
            ],
          ),
        ),
        if (local || lan || group.isNotEmpty) const SizedBox(width: 8),
        if (local) PillBadge('本机', color: NexDeskTokens.blue(context)),
        if (lan)
          PillBadge(
            '局域网',
            color: Theme.of(context).colorScheme.onSurfaceVariant,
          ),
        if (group.isNotEmpty) ...[
          if (lan) const SizedBox(width: 6),
          PillBadge(group),
        ],
      ],
    );
  }

  Widget _status(BuildContext context, String label, bool online) => PillBadge(
    label,
    dot: true,
    color: online
        ? NexDeskTokens.online(context)
        : Theme.of(context).colorScheme.onSurfaceVariant,
  );

  String _lastSeen(BuildContext context, int? seconds) {
    if (seconds == null || seconds <= 0) return '—';
    final time = DateTime.fromMillisecondsSinceEpoch(seconds * 1000);
    final date = MaterialLocalizations.of(context).formatShortDate(time);
    return '$date ${time.hour.toString().padLeft(2, '0')}:${time.minute.toString().padLeft(2, '0')}';
  }

  static String get _localName {
    try {
      return Platform.localHostname;
    } on OSError {
      return '这台电脑';
    }
  }

  static String get _system => switch (Platform.operatingSystem) {
    'macos' => 'macOS',
    'windows' => 'Windows',
    'linux' => 'Linux',
    final value => value,
  };
}
