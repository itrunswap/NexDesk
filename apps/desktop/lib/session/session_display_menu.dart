import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';

import '../connection/video_quality.dart';
import '../lan/native_collaboration.dart';
import '../lan/remote_surface.dart';
import '../lan/session_tools.dart';
import '../lan/session_window.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'cascading_menu.dart';
import 'session_display_controller.dart';
import 'session_display_modes.dart';

typedef SessionDisplayLayout = Widget Function(
  BuildContext context,
  List<Widget> actions,
  Widget floatingBranch,
);

class SessionDisplayMenu extends StatefulWidget {
  const SessionDisplayMenu({
    super.key,
    required this.session,
    required this.modes,
    required this.onOpenChanged,
    required this.layout,
    this.independentWindow = false,
  });
  final SessionDisplayController session;
  final SessionDisplayModes modes;
  final bool independentWindow;

  final ValueChanged<bool> onOpenChanged;
  final SessionDisplayLayout layout;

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
    final notice = NdToastOverlay.notifier(context);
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
    if (saved != null && !applied) {
      notice('偏好已保存。当前会话需要新版桌面内核才能调整锐化。');
    }
    if (saved == null) {
      notice('显示偏好未保存，请稍后重试。');
    }
  }

  Future<void> _quality(VideoQuality change) async {
    if (session.changingQuality ||
        !session.displayAvailable ||
        session.collaboration == null) {
      return;
    }
    final notice = NdToastOverlay.notifier(context);
    try {
      final applied = await session.changeQuality(change);
      final expected = change.fps == 0
          ? change.withCaps(fps: applied.fps)
          : change;
      if (!applied.matches(expected)) {
        notice('被控端仅支持部分设置，菜单显示实际确认值。');
      }
    } on CollaborationIssue catch (error) {
      notice('被控端未确认画质。${error.message}');
    }
  }

  Future<void> _setRendering(bool enabled) async {
    if (_saving) return;
    final target = session;
    final viewer = target.viewer;
    final notice = NdToastOverlay.notifier(context);
    final setting = DisplayPreference.acceleratedRendering;
    setState(() => _saving = true);
    try {
      if (!await target.setRenderingAcceleration(enabled)) {
        notice('本机当前无法切换 GPU 渲染。');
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
        notice('显示偏好未保存，请稍后重试。');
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
    child: NdMenuItem(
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
    final notice = NdToastOverlay.notifier(context);
    await state.apply(choice);
    if (state.issue case final message?) {
      notice(message);
    }
  }

  List<Widget> _resolution(Size monitor) {
    if (!modes.supported) {
      return [
        NdMenuItem(
          session.allows(CollaborationCapability.display)
              ? '当前显示器不可更改分辨率'
              : '未授予物理分辨率权限',
        ),
      ];
    }
    final active = modes.preview?.mode ?? modes.current;
    final canApply = !modes.busy && modes.preview == null;
    Widget choice(String name, PhysicalDisplayMode? mode) => NdMenuItem(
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
      if (modes.busy) const NdMenuItem('正在读取显示模式…'),
      if (modes.issue case final error?)
        NdMenuItem(error, onPressed: () => modes.load()),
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
    final resolvedPreset = SessionQualityPreset.of(quality);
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
        : session.info.chroma444
        ? '真彩 4:4:4 期间暂停'
        : _stillSupported == false
        ? '对端未启用'
        : _stillSupported == null
        ? '等待统计'
        : quality.profile == VideoProfile.smooth || (bandwidth ?? 4) < 4
        ? '当前画质已关闭'
        : '自动';
    final fps = quality.fps;
    final qualityItems = <Widget>[
      NdSubmenu(
        '画质调整',
        [
          for (final p in const [
            SessionQualityPreset.smooth,
            SessionQualityPreset.high,
            SessionQualityPreset.ultra,
            SessionQualityPreset.original,
            SessionQualityPreset.automatic,
          ])
            NdMenuItem(
              p.label,
              selected: resolvedPreset == p,
              onPressed: canSend
                  ? () => _quality(
                      p.at(
                        preferred.fps,
                        fixedFps: quality.fixedFps,
                        lowLatency: quality.lowLatency,
                        chroma444: quality.chroma444,
                      ),
                    )
                  : null,
            ),
          if (resolvedPreset == null) const NdMenuItem('自定义', selected: true),
        ],
        icon: Icons.tune,
        value: resolvedPreset?.label ?? '自定义',
        width: 168,
      ),
      NdSubmenu(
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
            NdMenuItem(
              n == 0 ? '自动' : '${n}Hz',
              selected: fps == n,
              onPressed: canSend
                  ? () => _quality(quality.withCaps(fps: n))
                  : null,
            ),
          const NdMenuItem('360Hz · 上限 240Hz'),
        ],
        icon: Icons.refresh,
        value: fps == 0 ? '自动' : '${fps}Hz',
        width: 168,
      ),
    ];
    final sizeItems = <Widget>[
      NdSubmenu(
        '屏幕分辨率',
        _resolution(monitor),
        icon: Icons.monitor_outlined,
        width: 300,
        onOpen: () => unawaited(modes.load()),
      ),
      NdSubmenu(
        '画面窗口适配',
        [
          for (final mode in const [SurfaceScale.original, SurfaceScale.fit])
            NdMenuItem(
              mode == SurfaceScale.fit ? '自动适应窗口' : '1:1 原始像素',
              selected: session.scale == mode && session.zoomPercent == null,
              onPressed: available ? () => session.setScale(mode) : null,
            ),
          if (widget.independentWindow)
            NdMenuItem(
              '窗口匹配画面尺寸',
              hint: '按原始像素调整本机窗口，超出工作区时等比缩小',
              onPressed: available && session.frames.width > 0
                  ? () async {
                      final notice = NdToastOverlay.notifier(context);
                      final resize = SessionWindow.fitFrame(
                        session.frames.width,
                        session.frames.height,
                      );
                      session.setScale(SurfaceScale.fit);
                      if (!await resize) {
                        notice('当前窗口无法调整大小。');
                      }
                    }
                  : null,
            ),
        ],
        icon: Icons.fit_screen_outlined,
        width: 232,
        value: session.zoomPercent != null
            ? '${session.zoomPercent}%'
            : session.scale == SurfaceScale.fit
            ? '适应窗口'
            : session.scale == SurfaceScale.original
            ? '原始比例'
            : '放大',
      ),
    ];
    final advancedItems = <Widget>[
      menuDivider,
      if (session.info.chroma444Available)
        _qualitySwitch(
          '真彩 4:4:4',
          quality.wantsChroma444,
          session.info.chroma444 ? 'HEVC 4:4:4 · BT.709 全色域' : '当前画面使用 4:2:0',
          quality.withCaps(
            fps: preferred.fps,
            chroma444: !quality.wantsChroma444,
          ),
        )
      else
        const NdMenuItem('真彩 4:4:4', hint: '当前连接使用兼容色度', toggle: false),
      _qualitySwitch(
        '极速刷新模式',
        lowLatency,
        '暂停静止画面的无损补传，优先传送实时视频',
        quality.withCaps(fps: preferred.fps, lowLatency: !lowLatency),
      ),
      if (hasMonitors)
        NdMenuItem(
          '多屏幕显示',
          toggle: session.quickDisplays,
          hint: '在此菜单快速选择被控显示器',
          onPressed: available
              ? () => session.setQuickDisplays(!session.quickDisplays)
              : null,
        ),
      if (hasMonitors && session.quickDisplays)
        NdSubmenu('切换显示器', [
          for (final display in session.info.displays)
            NdMenuItem(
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
      menuDivider,
      NdSubmenu(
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
            NdMenuItem(
              '渲染加速',
              toggle: accelerated,
              hint: '本机 GPU 负责色彩转换、锐化和缩放。',
              onPressed: available && !_saving
                  ? () => _setRendering(!accelerated)
                  : null,
            ),
          NdMenuItem('静帧无损 · $stillStatus', hint: '静止时补回原始 RGB 像素；活动时使用实时视频。'),
          menuDivider,
          _Sharpness(
            value: sharpness,
            saving: _saving,
            onSave: (v) => _save(DisplayPreference.sharpness, v),
          ),
          NdSubmenu(
            '带宽限制',
            [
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
                NdMenuItem(
                  b == null ? '按画质自动' : '$b Mbps',
                  selected: bandwidth == b,
                  hint: b == null ? '清除手动上限，由画质和网络决定码率' : null,
                  onPressed: canSend
                      ? () => _quality(
                          quality.withMaxMbps(b).withCaps(fps: preferred.fps),
                        )
                      : null,
                ),
            ],
            value: bandwidth == null ? '按画质自动' : '$bandwidth Mbps',
            width: 168,
          ),
          if (defaultTargetPlatform == TargetPlatform.macOS)
            NdMenuItem(
              '提亮暗部',
              toggle: session.liftShadows,
              onPressed: available
                  ? () => session.setLiftShadows(!session.liftShadows)
                  : null,
            ),
        ],
        icon: Icons.settings_outlined,
        width: 280,
      ),
      menuDivider,
      NdMenuItem(
        '媒体状态条',
        toggle: session.showMediaStatus,
        onPressed: available
            ? () => session.setMediaStatusVisible(!session.showMediaStatus)
            : null,
      ),
      NdMenuItem(
        '连接与媒体统计',
        icon: Icons.monitor_heart_outlined,
        trailingIcon: Icons.chevron_right,
        hint: session.receivedSummary,
        onPressed: available && session.collaboration != null
            ? SessionToolActions(context, session).diagnostics
            : null,
      ),
    ];
    void visibility(bool open) {
      widget.onOpenChanged(open);
      if (open) unawaited(_refresh());
    }

    final items = [...qualityItems, ...sizeItems, ...advancedItems];
    return widget.layout(
      context,
      [
        NdMenu(
          items: items,
          onOpenChanged: visibility,
          anchor: (menu) => Tooltip(
            message: '画质与刷新率',
            child: SizedBox(
              key: const ValueKey('session-display-trigger'),
              width: 92,
              child: NdButton(
                onPressed: available ? menu.toggle : null,
                icon: Icons.tune,
                size: NdButtonSize.sm,
                padding: const EdgeInsets.symmetric(horizontal: 6),
                trailing: const NdIcon(NdGlyph.chevronDown, size: 16),
                child: const Text('显示'),
              ),
            ),
          ),
        ),
      ],
      NdSubmenu(
        '显示',
        items,
        width: 272,
        icon: Icons.monitor_outlined,
        onOpen: _refresh,
      ),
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
    final p = context.nd;
    return Padding(
      padding: const EdgeInsets.fromLTRB(
        NdSpace.md,
        NdSpace.sm,
        NdSpace.md,
        NdSpace.sm,
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(child: Text('锐化强度', style: NdTextStyle.label)),
              Text(
                '$value%',
                style: NdTextStyle.label
                    .merge(NdTextStyle.tnum)
                    .copyWith(color: p.accentText),
              ),
            ],
          ),
          AbsorbPointer(
            absorbing: widget.saving,
            child: NdSlider(
              padding: const EdgeInsets.symmetric(vertical: NdSpace.md),
              min: 0,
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
            style: NdTextStyle.caption.copyWith(color: p.textSecondary),
          ),
        ],
      ),
    );
  }
}
