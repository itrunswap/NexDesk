import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';

import '../connection/video_quality.dart';
import '../lan/native_collaboration.dart';
import '../lan/remote_surface.dart';
import '../lan/session_window.dart';
import 'cascading_menu.dart';
import 'session_display_controller.dart';
import 'session_display_modes.dart';

class SessionDisplayMenu extends StatefulWidget {
  const SessionDisplayMenu({
    super.key,
    required this.session,
    required this.modes,
    this.onOpenChanged,
    this.independentWindow = false,
  });
  final SessionDisplayController session;
  final SessionDisplayModes modes;
  final bool independentWindow;

  /// A standalone anchor in focus view, or a branch of the floating menu.
  final ValueChanged<bool>? onOpenChanged;

  @override
  State<SessionDisplayMenu> createState() => _SessionDisplayMenuState();
}

class _SessionDisplayMenuState extends State<SessionDisplayMenu> {
  final _settings = <String, Object?>{};
  bool _saving = false;
  int? _pendingSharpness;
  bool? _stillSupported;
  int _revision = 0;
  SessionDisplayController get session => widget.session;
  SessionDisplayModes get modes => widget.modes;

  Future<void> _refresh() async {
    final media = session.collaboration?.inspect(session.viewer)['session'];
    final active = switch (media) {
      {'media': {'still_rgb': final bool enabled}} => enabled,
      _ => null,
    };
    if (_stillSupported != active) setState(() => _stillSupported = active);
    if (_saving) return;
    final revision = ++_revision;
    final prefs = await SessionWindow.displayPreferences();
    if (mounted && prefs != null && revision == _revision) {
      setState(() => _settings.addAll(prefs));
    }
  }

  Object _value(DisplayPreference setting) =>
      _settings[setting.key] ??
      setting.read(
        session.preferences,
        session.launch.settings.softwareEncoding,
      );

  Future<void> _save(DisplayPreference setting, Object value) async {
    if (_saving || !setting.accepts(value)) return;
    ++_revision;
    final messenger = ScaffoldMessenger.of(context);
    final target = session;
    final viewer = target.viewer;
    final sharpness = setting == DisplayPreference.sharpness
        ? value as int
        : null;
    final previous = sharpness == null ? null : _value(setting) as int;
    setState(() {
      _saving = true;
      _pendingSharpness = sharpness;
    });
    final applied = sharpness == null || target.setSharpness(sharpness);
    Map<String, Object?>? saved;
    try {
      saved = await SessionWindow.displayPreferences(setting.key, value);
    } finally {
      if (saved == null &&
          previous != null &&
          applied &&
          target.viewer == viewer) {
        target.setSharpness(previous);
      }
      if (mounted) {
        setState(() {
          if (saved case final prefs?) _settings.addAll(prefs);
          _pendingSharpness = null;
          _saving = false;
        });
      }
    }
    if (saved != null && !applied && messenger.mounted) {
      messenger.showSnackBar(
        const SnackBar(content: Text('偏好已保存。当前会话需要新版桌面内核才能调整锐化。')),
      );
    }
    if (saved == null && messenger.mounted) {
      messenger.showSnackBar(const SnackBar(content: Text('显示偏好未保存，请稍后重试。')));
    }
  }

  Future<void> _quality(VideoQuality change) async {
    if (session.changingQuality ||
        !session.displayAvailable ||
        session.collaboration == null) {
      return;
    }
    final messenger = ScaffoldMessenger.of(context);
    try {
      final applied = await session.changeQuality(change);
      final expected = change.fps == 0
          ? change.withCaps(fps: applied.fps)
          : change;
      if (!applied.matches(expected) && messenger.mounted) {
        messenger.showSnackBar(
          const SnackBar(content: Text('被控端仅支持部分设置，菜单显示实际确认值。')),
        );
      }
    } on CollaborationIssue catch (error) {
      if (messenger.mounted) {
        messenger.showSnackBar(
          SnackBar(content: Text('被控端未确认画质。${error.message}')),
        );
      }
    }
  }

  Future<void> _setRendering(bool enabled) async {
    if (_saving) return;
    final target = session;
    final viewer = target.viewer;
    final messenger = ScaffoldMessenger.of(context);
    final setting = DisplayPreference.acceleratedRendering;
    setState(() => _saving = true);
    try {
      if (!await target.setRenderingAcceleration(enabled)) {
        if (messenger.mounted) {
          messenger.showSnackBar(
            const SnackBar(content: Text('本机当前无法切换 GPU 渲染。')),
          );
        }
        return;
      }
      final saved = await SessionWindow.displayPreferences(
        setting.key,
        enabled,
      );
      if (saved == null) {
        if (target.viewer == viewer) {
          await target.setRenderingAcceleration(!enabled);
        }
        if (messenger.mounted) {
          messenger.showSnackBar(
            const SnackBar(content: Text('显示偏好未保存，请稍后重试。')),
          );
        }
      } else if (mounted) {
        _settings.addAll(saved);
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  Widget _qualitySwitch(
    String label,
    bool confirmed,
    String hint,
    VideoQuality change,
  ) => AbsorbPointer(
    // Keep keyboard focus while awaiting the ACK. _quality gates repeated
    // activation from the keyboard as well.
    absorbing: session.changingQuality,
    child: CascadeItem(
      label,
      hint: hint,
      toggle: confirmed,
      onPressed: session.displayAvailable && session.collaboration != null
          ? () => _quality(change)
          : null,
    ),
  );

  Future<void> _applyMode(PhysicalDisplayMode choice) async {
    final state = modes;
    final messenger = ScaffoldMessenger.of(context);
    await state.apply(choice);
    if (state.issue case final message? when messenger.mounted) {
      messenger.showSnackBar(SnackBar(content: Text(message)));
    }
  }

  List<Widget> _resolution(Size monitor) {
    if (!modes.supported) {
      return [
        CascadeItem(
          session.allows(CollaborationCapability.display)
              ? '当前显示器不可更改分辨率'
              : '未授予物理分辨率权限',
        ),
      ];
    }
    final active = modes.preview?.mode ?? modes.current;
    final canApply = !modes.busy && modes.preview == null;
    Widget choice(String name, PhysicalDisplayMode? mode) => CascadeItem(
      name,
      selected: mode != null && mode == active,
      onPressed: canApply && mode != null ? () => _applyMode(mode) : null,
    );
    final follow = modes.original;
    final nearest = modes.nearest(monitor);
    return [
      choice(
        '自适应当前显示器分辨率 (${monitor.width.round()}×${monitor.height.round()})',
        nearest,
      ),
      choice(
        '跟随被控分辨率${follow == null ? '' : ' (${follow.width}×${follow.height})'}',
        follow,
      ),
      menuDivider,
      for (final mode in modes.distinctSizes) choice(mode.sizeLabel, mode),
      if (modes.busy) const CascadeItem('正在读取显示模式…'),
      if (modes.issue case final error?)
        CascadeItem(error, onPressed: () => modes.load()),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final confirmed = session.appliedQuality;
    final preferred = session.preferredQuality;
    final quality = confirmed ?? preferred;
    final fixedFps = confirmed?.fixedFps ?? false;
    final lowLatency = confirmed?.lowLatency ?? false;
    final canSend =
        session.displayAvailable &&
        !session.changingQuality &&
        session.collaboration != null;
    final preset = SessionQualityPreset.of(quality);
    final hasMonitors = session.info.displays.length > 1;
    final available = session.displayAvailable;
    final monitor = View.of(context).display.size;
    final sharpness =
        _pendingSharpness ?? _value(DisplayPreference.sharpness) as int;
    final accelerated = const {
      'gpu_upload',
      'gpu_native',
    }.contains(session.info.renderBackend);
    final bandwidth = quality.maxMbps;
    final stillStatus = lowLatency
        ? '极速刷新已暂停'
        : _stillSupported == false
        ? '对端未启用'
        : _stillSupported == null
        ? '等待统计'
        : quality.profile == VideoProfile.smooth || (bandwidth ?? 4) < 4
        ? '当前画质已关闭'
        : '自动';
    final fps = quality.fps;
    final items = <Widget>[
      MenuBranch(
        '画质调整',
        [
          for (final p in const [
            SessionQualityPreset.smooth,
            SessionQualityPreset.high,
            SessionQualityPreset.ultra,
            SessionQualityPreset.original,
            SessionQualityPreset.automatic,
          ])
            CascadeItem(
              p.label,
              selected: preset == p,
              onPressed: canSend
                  ? () => _quality(
                      p.at(
                        preferred.fps,
                        fixedFps: quality.fixedFps,
                        lowLatency: quality.lowLatency,
                      ),
                    )
                  : null,
            ),
        ],
        icon: Icons.tune,
        value: session.changingQuality ? '应用中…' : preset?.label ?? '自定义',
      ),
      MenuBranch(
        '画面刷新率',
        [
          for (final n in <int>{
            0,
            30,
            60,
            144,
            240,
            if (fps > 0) fps,
          }.toList()..sort())
            CascadeItem(
              n == 0 ? '自动' : '${n}Hz',
              selected: fps == n,
              onPressed: canSend
                  ? () => _quality(quality.withCaps(fps: n))
                  : null,
            ),
          const CascadeItem('360Hz · 上限 240Hz'),
        ],
        icon: Icons.refresh,
        value: fps == 0 ? '自动' : '${fps}Hz',
      ),
      MenuBranch(
        '屏幕分辨率',
        _resolution(monitor),
        icon: Icons.monitor_outlined,
        width: 292,
        onOpen: () => unawaited(modes.load()),
      ),
      MenuBranch(
        '画面窗口适配',
        [
          for (final mode in const [SurfaceScale.original, SurfaceScale.fit])
            CascadeItem(
              mode == SurfaceScale.fit ? '自动适应窗口' : '原始比例（物理 1:1）',
              selected: session.scale == mode && session.zoomPercent == null,
              onPressed: available ? () => session.setScale(mode) : null,
            ),
          if (widget.independentWindow)
            CascadeItem(
              '窗口匹配画面尺寸',
              hint: '按原始像素调整本机窗口，超出工作区时等比缩小',
              onPressed: available && session.frames.width > 0
                  ? () async {
                      final messenger = ScaffoldMessenger.of(context);
                      final resize = SessionWindow.fitFrame(
                        session.frames.width,
                        session.frames.height,
                      );
                      session.setScale(SurfaceScale.fit);
                      if (!await resize && messenger.mounted) {
                        messenger.showSnackBar(
                          const SnackBar(content: Text('当前窗口无法调整大小。')),
                        );
                      }
                    }
                  : null,
            ),
        ],
        icon: Icons.fit_screen_outlined,
        value: session.zoomPercent != null
            ? '${session.zoomPercent}%'
            : session.scale == SurfaceScale.fit
            ? '适应窗口'
            : session.scale == SurfaceScale.original
            ? '原始比例'
            : '放大',
      ),
      menuDivider,
      CascadeItem(
        '多屏幕显示-窗口模式',
        toggle: hasMonitors && session.quickDisplays,
        hint: hasMonitors ? '在此菜单快速选择被控显示器' : '被控端仅有一个或尚未报告显示器',
        onPressed: hasMonitors && available
            ? () => session.setQuickDisplays(!session.quickDisplays)
            : null,
      ),
      if (hasMonitors && session.quickDisplays)
        MenuBranch('切换显示器', [
          for (final display in session.info.displays)
            CascadeItem(
              display.label,
              selected: session.info.selected == display.id,
              onPressed:
                  available &&
                      !session.switchingDisplay &&
                      !modes.busy &&
                      modes.preview == null
                  ? () => session.selectDisplay(display.id)
                  : null,
            ),
        ]),
      const CascadeItem('高动态范围 (HDR) · 阶段 2', toggle: false),
      const CascadeItem('真彩模式 (4:4:4) · 阶段 2', toggle: false),
      _qualitySwitch(
        '极速刷新模式',
        lowLatency,
        '暂停静止画面的无损补传，优先传送实时视频',
        quality.withCaps(fps: preferred.fps, lowLatency: !lowLatency),
      ),
      menuDivider,
      MenuBranch(
        '高级设置',
        [
          _qualitySwitch(
            '固定帧率',
            fixedFps,
            '远端画面静止时也按目标帧率提交',
            quality.withCaps(fps: preferred.fps, fixedFps: !fixedFps),
          ),
          if ((defaultTargetPlatform == TargetPlatform.windows ||
                  defaultTargetPlatform == TargetPlatform.macOS) &&
              session.info.renderBackend != null)
            CascadeItem(
              '渲染加速',
              toggle: accelerated,
              hint: '本机 GPU 负责色彩转换、锐化和缩放。',
              onPressed: available && !_saving
                  ? () => _setRendering(!accelerated)
                  : null,
            )
          else
            const CascadeItem('渲染加速 · 阶段 2', toggle: false),
          const CascadeItem('垂直同步 · 阶段 2', toggle: false),
          const CascadeItem('硬解优先 · 阶段 2', toggle: false),
          CascadeItem('静帧无损 · $stillStatus', hint: '静止时补回原始 RGB 像素；活动时使用实时视频。'),
          menuDivider,
          MenuBranch('锐化调整', [
            _Sharpness(
              value: sharpness,
              saving: _saving,
              onSave: (v) => _save(DisplayPreference.sharpness, v),
            ),
          ], value: '$sharpness%'),
          MenuBranch('带宽限制', [
            for (final b in <int?>{
              null,
              1,
              3,
              5,
              10,
              20,
              30,
              40,
              50,
              bandwidth,
            })
              CascadeItem(
                b == null ? '按画质自动' : '$b Mbps',
                selected: bandwidth == b,
                hint: b == null ? '清除手动上限，由画质和网络决定码率' : null,
                onPressed: canSend
                    ? () => _quality(
                        quality.withMaxMbps(b).withCaps(fps: preferred.fps),
                      )
                    : null,
              ),
          ], value: bandwidth == null ? '按画质自动' : '$bandwidth Mbps'),
          const CascadeItem('根据被控分辨率缩放鼠标大小 · 阶段 2', toggle: false),
          if (defaultTargetPlatform == TargetPlatform.macOS)
            CascadeItem(
              '提亮暗部',
              toggle: session.liftShadows,
              onPressed: available
                  ? () => session.setLiftShadows(!session.liftShadows)
                  : null,
            ),
        ],
        icon: Icons.settings_outlined,
        width: 256,
      ),
      menuDivider,
      CascadeItem(
        '媒体状态条',
        toggle: session.showMediaStatus,
        onPressed: available
            ? () => session.setMediaStatusVisible(!session.showMediaStatus)
            : null,
      ),
      Padding(
        padding: const EdgeInsets.fromLTRB(6, 3, 6, 4),
        child: Text(
          session.receivedSummary,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: Theme.of(context).textTheme.labelSmall?.copyWith(fontSize: 11),
        ),
      ),
    ];
    if (widget.onOpenChanged case final changed?) {
      return CascadingMenu(
        items: items,
        onOpenChanged: (open) {
          changed(open);
          if (open) unawaited(_refresh());
        },
        anchor: (menu) => OutlinedButton.icon(
          onPressed: available
              ? () => menu.isOpen ? menu.close() : menu.open()
              : null,
          icon: const Icon(Icons.monitor_outlined, size: 16),
          label: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              const Text('显示'),
              const SizedBox(
                height: 13,
                child: VerticalDivider(width: 14, thickness: 1),
              ),
              Text.rich(
                TextSpan(
                  text: '${session.frameRateLabel} · ',
                  children: [
                    TextSpan(
                      text: session.latencyLabel,
                      style: TextStyle(
                        color: Theme.of(context).colorScheme.primary,
                      ),
                    ),
                  ],
                ),
                style: Theme.of(context).textTheme.labelSmall,
              ),
              const Icon(Icons.expand_more, size: 16),
            ],
          ),
        ),
      );
    }
    return MenuBranch(
      '显示',
      items,
      width: 252,
      icon: Icons.monitor_outlined,
      onOpen: _refresh,
    );
  }
}

class _Sharpness extends StatefulWidget {
  const _Sharpness({
    required this.value,
    required this.saving,
    required this.onSave,
  });
  final int value;
  final bool saving;
  final Future<void> Function(int) onSave;
  @override
  State<_Sharpness> createState() => _SharpnessState();
}

class _SharpnessState extends State<_Sharpness> {
  int? _draft;

  @override
  void didUpdateWidget(covariant _Sharpness oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.value != widget.value && _draft == widget.value) {
      _draft = null;
    }
  }

  Future<void> _commit(double next) async {
    if (widget.saving) return;
    final value = next.round();
    if (_draft != value) setState(() => _draft = value);
    try {
      await widget.onSave(value);
    } finally {
      // A rejected or unchanged value may never reach didUpdateWidget.
      if (mounted && _draft != null) setState(() => _draft = null);
    }
  }

  @override
  Widget build(BuildContext context) {
    final value = _draft ?? widget.value;
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 10, 12, 6),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(child: Text('锐化强度', style: theme.textTheme.labelLarge)),
              Text(
                '$value%',
                style: theme.textTheme.labelLarge?.copyWith(
                  color: theme.colorScheme.primary,
                ),
              ),
            ],
          ),
          AbsorbPointer(
            absorbing: widget.saving,
            child: Slider(
              padding: const EdgeInsets.symmetric(vertical: 12),
              value: value.toDouble(),
              max: 300,
              divisions: 30,
              semanticFormatterCallback: (v) => '${v.round()}%',
              onChanged: (v) {
                if (!widget.saving) setState(() => _draft = v.round());
              },
              onChangeEnd: _commit,
            ),
          ),
          Text(
            '100% 保留原始边缘',
            style: theme.textTheme.labelSmall?.copyWith(
              color: theme.colorScheme.onSurfaceVariant,
            ),
          ),
        ],
      ),
    );
  }
}
