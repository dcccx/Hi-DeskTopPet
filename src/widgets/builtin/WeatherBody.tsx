import { useCallback, useEffect, useRef, useState } from 'react'

import { describeError, weatherNow, type WeatherNow } from '@/core/api'
import './builtin.css'

export interface WeatherConfig {
  /** 城市名，缺省「北京」 */
  city?: string
}

const DEFAULT_CITY = '北京'
const REFRESH_MS = 10 * 60 * 1000

/**
 * 天气内容（内置 widget）
 *
 * 数据经 Rust `weather_now` 查 Open-Meteo（免 Key）；当前天气变化慢，10 分钟刷新一次，
 * 切回可见时补一次。点城市名可切换编辑城市并保存到实例 config。
 */
export function WeatherBody({
  config,
  onChange,
}: {
  config: WeatherConfig
  onChange: (patch: WeatherConfig) => void
}) {
  const city = (config.city ?? DEFAULT_CITY).trim() || DEFAULT_CITY
  const [data, setData] = useState<WeatherNow | null>(null)
  const [error, setError] = useState('')
  const [editing, setEditing] = useState(false)
  const [draft, setDraft] = useState(city)
  const [busy, setBusy] = useState(false)
  const seqRef = useRef(0)

  const load = useCallback(async (target: string) => {
    const seq = ++seqRef.current
    setBusy(true)
    setError('')
    try {
      const next = await weatherNow(target)
      if (seq === seqRef.current) setData(next)
    } catch (err) {
      if (seq === seqRef.current) {
        setError(describeError(err))
        setData(null)
      }
    } finally {
      if (seq === seqRef.current) setBusy(false)
    }
  }, [])

  useEffect(() => {
    void load(city)
    const timer = window.setInterval(() => void load(city), REFRESH_MS)
    const onVisibility = (): void => {
      if (!document.hidden) void load(city)
    }
    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      window.clearInterval(timer)
      document.removeEventListener('visibilitychange', onVisibility)
    }
  }, [city, load])

  useEffect(() => {
    setDraft(city)
  }, [city])

  const commitCity = (): void => {
    const next = draft.trim().slice(0, 40)
    setEditing(false)
    if (!next || next === city) {
      setDraft(city)
      return
    }
    onChange({ city: next })
  }

  return (
    <div className="bw-weather">
      <div className="bw-weather-head">
        {editing ? (
          <span className="bw-weather-edit">
            <input
              autoFocus
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') commitCity()
                if (event.key === 'Escape') {
                  setDraft(city)
                  setEditing(false)
                }
              }}
              onBlur={commitCity}
              maxLength={40}
              aria-label="天气城市"
              className="bw-weather-input"
            />
          </span>
        ) : (
          <button
            type="button"
            className="bw-weather-city"
            title="点击切换城市"
            onClick={() => setEditing(true)}
          >
            {city}
            {data?.region ? <span className="bw-weather-region">{data.region}</span> : null}
          </button>
        )}
        <button
          type="button"
          className="bw-chip"
          title="刷新天气"
          aria-label="刷新天气"
          disabled={busy}
          onClick={() => void load(city)}
        >
          {busy ? '…' : '↻'}
        </button>
      </div>

      {error ? (
        <p className="bw-note bw-weather-error" title={error}>
          天气获取失败：{error}
        </p>
      ) : !data ? (
        <p className="bw-note">正在获取天气…</p>
      ) : (
        <>
          <div className="bw-weather-main">
            <WeatherIcon code={data.weatherCode} isDay={data.isDay !== 0} />
            <span className="bw-weather-temp numeric">
              {typeof data.temperature === 'number' ? `${Math.round(data.temperature)}°` : '—'}
            </span>
            <span className="bw-weather-desc">{data.description}</span>
          </div>
          <div className="bw-weather-meta">
            <span>
              湿度 {typeof data.humidity === 'number' ? `${Math.round(data.humidity)}%` : '—'}
            </span>
            <span>
              风速 {typeof data.windSpeed === 'number' ? `${Math.round(data.windSpeed)} km/h` : '—'}
            </span>
          </div>
        </>
      )}
    </div>
  )
}

type WeatherKind = 'clear' | 'partly' | 'cloudy' | 'fog' | 'drizzle' | 'rain' | 'snow' | 'thunder'

function weatherKind(code: number | null): WeatherKind {
  if (code === null) return 'cloudy'
  if (code === 0 || code === 1) return 'clear'
  if (code === 2) return 'partly'
  if (code === 3) return 'cloudy'
  if (code === 45 || code === 48) return 'fog'
  if (code >= 51 && code <= 57) return 'drizzle'
  if (code >= 61 && code <= 67) return 'rain'
  if (code >= 80 && code <= 82) return 'rain'
  if (code >= 71 && code <= 77) return 'snow'
  if (code === 85 || code === 86) return 'snow'
  if (code >= 95) return 'thunder'
  return 'cloudy'
}

/**
 * 随天气变化的动态图标（纯 SVG + CSS 动效，无额外图片资源）
 *
 * 白天晴朗是旋转的太阳，夜间是月亮 + 闪烁星星；云、雨、雪、雷暴各自带轻量动效。
 * 尊重 prefers-reduced-motion（见 builtin.css）。
 */
function WeatherIcon({ code, isDay }: { code: number | null; isDay: boolean }) {
  const kind = weatherKind(code)
  const showSun = kind === 'clear' || kind === 'partly'
  return (
    <svg className="bw-wi" viewBox="0 0 64 64" aria-hidden="true">
      {(kind === 'cloudy' ||
        kind === 'partly' ||
        kind === 'fog' ||
        kind === 'rain' ||
        kind === 'drizzle' ||
        kind === 'snow' ||
        kind === 'thunder') && (
        <g className="bw-wi-cloud">
          <path
            d="M18 40h27a9 9 0 0 0 1.5-17.9A13 13 0 0 0 21 19.5 10.5 10.5 0 0 0 18 40z"
            fill="#cbd5e1"
          />
        </g>
      )}
      {showSun && !isDay && (
        <g className="bw-wi-moon">
          <path d="M40 14a15 15 0 1 0 9 25 12 12 0 0 1-9-25z" fill="#fbbf24" />
          <circle className="bw-wi-star" cx="46" cy="17" r="1.6" fill="#fde68a" />
          <circle className="bw-wi-star bw-wi-delay" cx="52" cy="26" r="1.2" fill="#fde68a" />
        </g>
      )}
      {showSun && isDay && (
        <g className="bw-wi-sun" transform="translate(32 32) scale(0.9) translate(-32 -32)">
          <circle cx="32" cy="32" r="10" fill="#fbbf24" />
          {Array.from({ length: 8 }, (_, i) => {
            const angle = (i * Math.PI) / 4
            const x1 = 32 + Math.cos(angle) * 15
            const y1 = 32 + Math.sin(angle) * 15
            const x2 = 32 + Math.cos(angle) * 20
            const y2 = 32 + Math.sin(angle) * 20
            return (
              <line
                key={i}
                x1={x1}
                y1={y1}
                x2={x2}
                y2={y2}
                stroke="#fbbf24"
                strokeWidth="2.6"
                strokeLinecap="round"
              />
            )
          })}
        </g>
      )}
      {kind === 'fog' && (
        <g className="bw-wi-fog" stroke="#94a3b8" strokeWidth="2.4" strokeLinecap="round">
          <line x1="14" y1="47" x2="46" y2="47" />
          <line x1="20" y1="53" x2="52" y2="53" />
        </g>
      )}
      {(kind === 'rain' || kind === 'drizzle') && (
        <g stroke="#38bdf8" strokeWidth="2.6" strokeLinecap="round">
          <line className="bw-wi-drop" x1="24" y1="44" x2="21" y2="52" />
          <line className="bw-wi-drop bw-wi-delay" x1="34" y1="44" x2="31" y2="52" />
          <line className="bw-wi-drop bw-wi-delay2" x1="44" y1="44" x2="41" y2="52" />
        </g>
      )}
      {kind === 'snow' && (
        <g fill="#e0f2fe">
          <circle className="bw-wi-snow" cx="24" cy="47" r="2.2" />
          <circle className="bw-wi-snow bw-wi-delay" cx="34" cy="50" r="2.2" />
          <circle className="bw-wi-snow bw-wi-delay2" cx="44" cy="47" r="2.2" />
        </g>
      )}
      {kind === 'thunder' && (
        <path
          className="bw-wi-bolt"
          d="M34 38l-8 12h6l-3 10 12-15h-6l4-7z"
          fill="#facc15"
          stroke="#f59e0b"
          strokeWidth="1.4"
          strokeLinejoin="round"
        />
      )}
    </svg>
  )
}
