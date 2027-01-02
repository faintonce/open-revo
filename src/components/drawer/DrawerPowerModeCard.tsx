import React, { useEffect, useMemo, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { HardwareState, PowerMode } from '../../types/hardware';
import { ModelCapabilities } from '../../plugins/plugin_manifest';
import { useTurboSubmode } from '../../hooks/useTurboSubmode';
import { Zap, Shield, Flame, Sliders, Snowflake } from 'lucide-react';
import { trText, useI18n } from '../../i18n/I18nContext';

interface DrawerPowerModeCardProps {
  status: HardwareState;
  capabilities?: ModelCapabilities;
  onSetPowerMode: (mode: PowerMode) => void;
  checkOemGuard: (action: () => void) => void;
  onExpandDashboard: (tab?: 'overview' | 'gpu' | 'tuning' | 'lighting' | 'water' | 'system' | 'sponsor' | 'custom_tuning') => void;
}

export const DrawerPowerModeCard: React.FC<DrawerPowerModeCardProps> = ({
  status,
  capabilities,
  onSetPowerMode,
  checkOemGuard,
  onExpandDashboard,
}) => {
  useI18n();
  const isThinLight = capabilities?.form_factor === 'thin_light' || capabilities?.discrete_gpu === false;
  const hasCustomMode = capabilities?.power_modes ? capabilities.power_modes.includes('custom') : !isThinLight;
  const [gpuOc, setGpuOc] = useState<{ on: boolean; busy: boolean; error: boolean }>({ on: false, busy: false, error: false });
  const [ocDefaults, setOcDefaults] = useState<{ core: number; mem: number }>({ core: 105, mem: 250 });

  useEffect(() => {
    invoke<any>('get_app_config')
      .then((cfg) => {
        if (!cfg) return;
        const core = Number(cfg.gpu_oc_core_mhz);
        const mem = Number(cfg.gpu_oc_mem_mhz);
        setOcDefaults({
          core: Number.isFinite(core) && core >= 0 ? core : 105,
          mem: Number.isFinite(mem) && mem >= 0 ? mem : 250,
        });
      })
      .catch(() => { });
  }, []);
  // 狂暴子模式（静音/高能）：只有能力位满足的机型才显示入口
  const turboSub = useTurboSubmode();

  // OC 状态：初始查配置与驱动 + 跟随 host 的 turbo-oc-changed / gpu-clock-offsets-changed
  useEffect(() => {
    let alive = true;
    invoke<any>('get_app_config')
      .then((cfg) => {
        if (!alive) return;
        if (cfg && typeof cfg.turbo_oc_enabled === 'boolean') {
          setGpuOc((s) => ({ ...s, on: cfg.turbo_oc_enabled }));
        }
      })
      .catch(() => { });

    let unlistenTurboOc: any = null;
    let unlistenOffsets: any = null;

    listen('turbo-oc-changed', (e: any) => {
      if (!alive) return;
      const p = (e && e.payload) || {};
      if (typeof p.enabled === 'boolean') {
        setGpuOc((s) => ({ ...s, on: p.enabled, busy: false, error: false }));
      }
    }).then((f) => { unlistenTurboOc = f; }).catch(() => { });

    listen('gpu-clock-offsets-changed', (e: any) => {
      if (!alive) return;
      const p = (e && e.payload) || {};
      const core = Number(p.core_offset_mhz) || 0;
      const mem = Number(p.mem_offset_mhz) || 0;
      if (status.power_mode === 3) {
        setGpuOc((s) => ({ ...s, on: core !== 0 || mem !== 0 }));
      }
    }).then((f) => { unlistenOffsets = f; }).catch(() => { });

    return () => {
      alive = false;
      try { if (unlistenTurboOc) unlistenTurboOc(); } catch { /* ignore */ }
      try { if (unlistenOffsets) unlistenOffsets(); } catch { /* ignore */ }
    };
  }, [status.power_mode]);

  // 静音/高能 分段按钮：先确保进入狂暴档，再应用子模式
  const applyTurboSeg = (silent: boolean) => {
    checkOemGuard(() => {
      if (status.power_mode !== 3) {
        onSetPowerMode(3);
      }
      void turboSub.apply(silent);
    });
  };

  // OC 开关：文字固定 OC，开=高亮，关=普通；只跟随当前激活的狂暴子模式按钮显示
  const renderOcChip = (restricted: boolean) => {
    if (status.power_mode !== 3 || restricted) return null;
    return (
      <button
        className={`gpu-oc-chip${gpuOc.on ? ' is-applied' : ''}${gpuOc.error ? ' is-error' : ''}`}
        title={gpuOc.on
          ? `GPU OC 已开启（核心 +${ocDefaults.core} MHz / 显存 +${ocDefaults.mem} MHz），点击关闭`
          : `GPU OC 未开启，点击开启（核心 +${ocDefaults.core} MHz / 显存 +${ocDefaults.mem} MHz）`}
        onClick={async (e) => {
          e.stopPropagation();
          if (gpuOc.busy) return;
          const next = !gpuOc.on;
          setGpuOc((s) => ({ ...s, busy: true, error: false }));
          try {
            await invoke('set_turbo_oc_enabled', { enabled: next });
            setGpuOc({ on: next, busy: false, error: false });
          } catch (err) {
            console.warn('[DrawerPowerModeCard] toggle gpu oc failed:', err);
            setGpuOc((s) => ({ ...s, busy: false, error: true }));
          }
        }}
      >
        OC
      </button>
    );
  };

  // Current power mode description
  const modeDesc = useMemo(() => {
    switch (status.power_mode) {
      case 1:
        return trText('办公模式');
      case 2:
        return trText('均衡模式');
      case 3:
        return trText('狂暴模式');
      case 4:
        return hasCustomMode ? trText('极客自定义调校') : trText('均衡模式');
      default:
        return trText('均衡模式');
    }
  }, [status.power_mode, hasCustomMode]);

  return (
    <div className="m-card">
      <div className="m-card-header">
        <div className="m-header-left">
          <Zap size={13} style={{ color: 'var(--theme-pwr)' }} />
          <span>{trText('性能模式:')}</span>
          <span style={{ color: 'var(--theme-pwr)', fontWeight: 700 }}>{modeDesc}</span>
        </div>
        <div className="m-header-right" style={{ color: 'var(--theme-pwr)' }}>
          CPU: {status.cpu_temp > 0 ? `${status.cpu_temp}°C` : '--'} · Fan: {status.cpu_fan_rpm > 0 ? `${status.cpu_fan_rpm} RPM` : trText('静音')}
        </div>
      </div>

      <div className={turboSub.supported ? 'm-pwr-row' : (hasCustomMode ? 'm-grid-4' : 'm-grid-3')}>
        <button
          className="m-btn-action"
          style={
            status.power_mode === 1
              ? {
                background: 'var(--theme-pwr-dim)',
                borderColor: 'var(--theme-pwr-border)',
                color: 'var(--theme-pwr)',
                boxShadow: '0 0 12px var(--theme-pwr-glow)',
              }
              : {}
          }
          onClick={() => checkOemGuard(() => onSetPowerMode(1))}
        >
          <Shield size={14} />
          <span style={{ fontSize: '10.5px', fontWeight: 600 }}>{trText('办公')}</span>
        </button>

        <button
          className="m-btn-action"
          style={
            status.power_mode === 2
              ? {
                background: 'var(--theme-pwr-dim)',
                borderColor: 'var(--theme-pwr-border)',
                color: 'var(--theme-pwr)',
                boxShadow: '0 0 12px var(--theme-pwr-glow)',
              }
              : {}
          }
          onClick={() => checkOemGuard(() => onSetPowerMode(2))}
        >
          <Zap size={14} />
          <span style={{ fontSize: '10.5px', fontWeight: 600 }}>{trText('均衡')}</span>
        </button>

        {(() => {
          const isRestricted = !isThinLight && status.is_dc_online === false && !status.unlock_battery_power_limit;
          return (
            <>
            <div className="gpu-oc-wrap">
              {turboSub.supported ? (
                <div className="turbo-seg">
                  <button
                    className={`m-btn-action turbo-seg-item${status.power_mode === 3 && turboSub.silent ? ' active' : ''}`}
                    disabled={isRestricted || turboSub.busy}
                    title={isRestricted ? trText('电池供电或受限供电下不可用，需接入原装电源适配器') : trText('静音狂暴：狂暴档内的安静子模式')}
                    onClick={() => { if (!isRestricted) applyTurboSeg(true); }}
                  >
                    {status.power_mode === 3 && turboSub.silent && renderOcChip(isRestricted)}
                    <Snowflake size={14} />
                    <span style={{ fontSize: '9.5px', fontWeight: 600 }}>
                      {isRestricted ? trText('静音') : trText('静音狂暴')}
                    </span>
                  </button>
                  <button
                    className={`m-btn-action turbo-seg-item${status.power_mode === 3 && !turboSub.silent ? ' active' : ''}`}
                    disabled={isRestricted || turboSub.busy}
                    title={isRestricted ? trText('电池供电或受限供电下不可用，需接入原装电源适配器') : trText('高能狂暴：狂暴档内的高能/极限子模式')}
                    onClick={() => { if (!isRestricted) applyTurboSeg(false); }}
                  >
                    {status.power_mode === 3 && !turboSub.silent && renderOcChip(isRestricted)}
                    <Flame size={14} />
                    <span style={{ fontSize: '9.5px', fontWeight: 600 }}>
                      {isRestricted ? trText('高能') : trText('高能狂暴')}
                    </span>
                  </button>
                  {turboSub.error && (
                    <div role="alert" style={{ fontSize: '10px', color: 'var(--theme-pwr)' }}>{turboSub.error}</div>
                  )}
                </div>
              ) : (
                <button
                  className="m-btn-action"
                  disabled={isRestricted}
                  style={{
                    ...(status.power_mode === 3
                      ? {
                        background: 'var(--theme-pwr-dim)',
                        borderColor: 'var(--theme-pwr-border)',
                        color: 'var(--theme-pwr)',
                        boxShadow: '0 0 12px var(--theme-pwr-glow)',
                      }
                      : {}),
                    ...(isRestricted
                      ? {
                        opacity: 0.45,
                        cursor: 'not-allowed',
                        filter: 'grayscale(0.6)',
                      }
                      : {}),
                  }}
                  title={isRestricted ? trText('电池供电或受限供电下不可用，需接入原装电源适配器') : trText('狂暴模式')}
                  onClick={() => {
                    if (isRestricted) return;
                    checkOemGuard(() => onSetPowerMode(3));
                  }}
                >
                  {renderOcChip(isRestricted)}
                  <Flame size={14} />
                  <span style={{ fontSize: '10.5px', fontWeight: 600 }}>
                    {isRestricted ? trText('狂暴 (需电源)') : trText('狂暴')}
                  </span>
                </button>
              )}
                </div>

              {hasCustomMode && (
                <button
                  className="m-btn-action"
                  disabled={isRestricted}
                  style={{
                    ...(status.power_mode === 4
                      ? {
                        background: 'var(--theme-pwr-dim)',
                        borderColor: 'var(--theme-pwr-border)',
                        color: 'var(--theme-pwr)',
                        boxShadow: '0 0 12px var(--theme-pwr-glow)',
                      }
                      : {}),
                    ...(isRestricted
                      ? {
                        opacity: 0.45,
                        cursor: 'not-allowed',
                        filter: 'grayscale(0.6)',
                      }
                      : {}),
                  }}
                  title={
                    isRestricted
                      ? trText('电池供电或受限供电下不可用，需接入原装电源适配器')
                      : status.power_mode === 4
                      ? trText('已激活极客模式，再次点击打开高级调校大面板')
                      : trText('切换为极客自定义模式')
                  }
                  onClick={() => {
                    if (isRestricted) return;
                    checkOemGuard(() => {
                      if (status.power_mode === 4) {
                        onExpandDashboard('custom_tuning');
                      } else {
                        onSetPowerMode(4);
                      }
                    });
                  }}
                >
                  <Sliders size={14} />
                  <span style={{ fontSize: '10.5px', fontWeight: 600 }}>
                    {isRestricted ? trText('极客 (需电源)') : trText('极客调校')}
                  </span>
                </button>
              )}
            </>
          );
        })()}
      </div>
    </div>
  );
};
