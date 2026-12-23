//! 天气小工具的数据源（Open-Meteo：geocoding + forecast，免 Key）
//!
//! 只读 HTTPS GET，主机白名单写死在这两处，不暴露给扩展 / Agent 的通用抓取。

use serde::Serialize;

use crate::netget;
use crate::petwidget::parse_https;

/// 当前天气（给「天气」小工具用）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherNow {
    /// 城市名（规范化后的显示名）
    pub city: String,
    /// 省 / 国家（可能为空）
    pub region: String,
    pub temperature: Option<f64>,
    pub humidity: Option<f64>,
    pub wind_speed: Option<f64>,
    pub weather_code: Option<i64>,
    /// 是否白天（1 白天 / 0 夜间；读不到为 None）
    pub is_day: Option<i64>,
    /// 天气状况中文描述
    pub description: String,
}

/// 查询某个城市的当前天气
#[tauri::command]
pub async fn weather_now(city: String) -> Result<WeatherNow, String> {
    // A5：完全离线模式（本地模型）不发起任何外网请求
    let offline = crate::commands::config::get_config()
        .unwrap_or_default()
        .ai
        .map(|ai| ai.is_fully_offline())
        .unwrap_or(false);
    if offline {
        return Err("当前为完全离线模式（本地模型），天气查询需要联网，已禁用".to_string());
    }
    let city = city.trim().to_string();
    if city.is_empty() {
        return Err("请先填写城市名".to_string());
    }
    if city.chars().count() > 40 {
        return Err("城市名太长（最多 40 字）".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || fetch_weather(&city))
        .await
        .map_err(|e| format!("天气查询线程异常：{e}"))?
}

pub(crate) fn fetch_weather(city: &str) -> Result<WeatherNow, String> {
    let encoded = percent_encode(city);
    let geo_url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=1&language=zh&format=json"
    );
    let geo_parsed = parse_https(&geo_url)?;
    let geo = netget::get(&geo_parsed, 256 * 1024)
        .map_err(|e| format!("解析城市失败（geocoding-api.open-meteo.com）：{e}"))?;
    if geo.status != 200 {
        return Err(format!("解析城市失败：HTTP {}", geo.status));
    }
    let geo_json: serde_json::Value =
        serde_json::from_slice(&geo.body).map_err(|e| format!("城市数据解析失败：{e}"))?;
    let first = geo_json
        .get("results")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| format!("找不到城市「{city}」，请换个写法（例如拼音或英文）"))?;
    let lat = first
        .get("latitude")
        .and_then(|v| v.as_f64())
        .ok_or_else(|| "城市结果缺少纬度".to_string())?;
    let lon = first
        .get("longitude")
        .and_then(|v| v.as_f64())
        .ok_or_else(|| "城市结果缺少经度".to_string())?;
    let name = first
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(city)
        .to_string();
    let region = [first.get("admin1"), first.get("country")]
        .into_iter()
        .filter_map(|v| v.and_then(|s| s.as_str()))
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ");

    let forecast_url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m,relative_humidity_2m,weather_code,wind_speed_10m,is_day&timezone=auto"
    );
    let forecast_parsed = parse_https(&forecast_url)?;
    let forecast = netget::get(&forecast_parsed, 512 * 1024)
        .map_err(|e| format!("获取天气失败（api.open-meteo.com）：{e}"))?;
    if forecast.status != 200 {
        return Err(format!("获取天气失败：HTTP {}", forecast.status));
    }
    let forecast_json: serde_json::Value =
        serde_json::from_slice(&forecast.body).map_err(|e| format!("天气数据解析失败：{e}"))?;
    let current = forecast_json
        .get("current")
        .ok_or_else(|| "天气数据缺少 current 字段".to_string())?;
    let temperature = current.get("temperature_2m").and_then(|v| v.as_f64());
    let humidity = current.get("relative_humidity_2m").and_then(|v| v.as_f64());
    let wind_speed = current.get("wind_speed_10m").and_then(|v| v.as_f64());
    let weather_code = current.get("weather_code").and_then(|v| v.as_i64());
    let is_day = current.get("is_day").and_then(|v| v.as_i64());
    Ok(WeatherNow {
        city: name,
        region,
        temperature,
        humidity,
        wind_speed,
        weather_code,
        is_day,
        description: weather_description(weather_code).to_string(),
    })
}

/// WMO 天气代码 → 中文描述（Open-Meteo 文档）
fn weather_description(code: Option<i64>) -> &'static str {
    match code {
        Some(0) => "晴",
        Some(1) => "大致晴朗",
        Some(2) => "多云",
        Some(3) => "阴",
        Some(45) | Some(48) => "雾",
        Some(51) | Some(53) | Some(55) => "毛毛雨",
        Some(56) | Some(57) => "冻毛毛雨",
        Some(61) | Some(63) | Some(65) => "雨",
        Some(66) | Some(67) => "冻雨",
        Some(71) | Some(73) | Some(75) => "雪",
        Some(77) => "米雪",
        Some(80) | Some(81) | Some(82) => "阵雨",
        Some(85) | Some(86) => "阵雪",
        Some(95) => "雷暴",
        Some(96) | Some(99) => "雷暴伴冰雹",
        _ => "未知",
    }
}

/// 城市名里的非 ASCII（中文）与保留字符做百分号编码
fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.as_bytes() {
        let b = *byte;
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{percent_encode, weather_description};

    #[test]
    fn maps_weather_codes_and_encodes_city() {
        assert_eq!(weather_description(Some(0)), "晴");
        assert_eq!(weather_description(Some(95)), "雷暴");
        assert_eq!(weather_description(None), "未知");
        assert_eq!(percent_encode("北京"), "%E5%8C%97%E4%BA%AC");
        assert_eq!(percent_encode("New York"), "New%20York");
    }
}
