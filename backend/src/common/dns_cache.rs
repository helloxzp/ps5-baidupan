//! 域名解析缓存（参考 BaiduPCS-Go 的 dnscache）：解析过的 IP 记 10 分钟，建新连接不用每次重新查；
//! 过期后重新解析失败时先用旧 IP（DNS 偶尔抽风不至于整个请求失败）。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

const TTL: Duration = Duration::from_secs(600);
/// ponytail: 超过这么多个域名就整个清空，够用；要更精细再换 LRU
const MAX_HOSTS: usize = 256;

#[derive(Default)]
pub struct CachedResolver {
    cache: Mutex<HashMap<String, (Instant, Vec<SocketAddr>)>>,
}

/// 所有 HTTP 客户端共用一份
pub static RESOLVER: LazyLock<Arc<CachedResolver>> = LazyLock::new(Default::default);

impl CachedResolver {
    fn get(&self, host: &str) -> Option<(bool, Vec<SocketAddr>)> {
        let cache = self.cache.lock().ok()?;
        cache.get(host).map(|(at, addrs)| (at.elapsed() < TTL, addrs.clone()))
    }

    fn put(&self, host: String, addrs: Vec<SocketAddr>) {
        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= MAX_HOSTS && !cache.contains_key(&host) {
                cache.clear();
            }
            cache.insert(host, (Instant::now(), addrs));
        }
    }
}

impl Resolve for CachedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let cached = self.get(&host);
        if let Some((true, addrs)) = &cached {
            let addrs: Addrs = Box::new(addrs.clone().into_iter());
            return Box::pin(async move { Ok(addrs) });
        }
        let this = RESOLVER.clone();
        Box::pin(async move {
            // 百度的域名先问国内公共 DNS：主机若设了国外 DNS（1.1.1.1 等），passport.baidu.com
            // 会被解析到海外节点 45.113.x，从国内连过去经常超时，二维码要等十几秒甚至失败
            if is_baidu(&host) {
                if let Some(found) = doh_lookup(&host).await {
                    this.put(host, found.clone());
                    return Ok(Box::new(found.into_iter()) as Addrs);
                }
            }
            let looked = tokio::net::lookup_host((host.clone(), 0u16)).await;
            match looked {
                Ok(found) => {
                    let found: Vec<SocketAddr> = found.collect();
                    if !found.is_empty() {
                        this.put(host, found.clone());
                    }
                    Ok(Box::new(found.into_iter()) as Addrs)
                }
                // 重新解析失败：有旧 IP 先用着
                Err(e) => match cached {
                    Some((_, stale)) => Ok(Box::new(stale.into_iter()) as Addrs),
                    None => Err(Box::new(e) as Box<dyn std::error::Error + Send + Sync>),
                },
            }
        })
    }
}

fn is_baidu(host: &str) -> bool {
    ["baidu.com", "baidupcs.com", "bdstatic.com"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// 国内公共 DNS 的 HTTPS 查询（JSON 接口，用 IP 访问不用先解析）：阿里，不通再试腾讯 DNSPod。
/// 都失败返回 None，退回系统解析。
async fn doh_lookup(host: &str) -> Option<Vec<SocketAddr>> {
    static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
        reqwest::Client::builder().timeout(Duration::from_secs(3)).no_proxy().build().ok()
    });
    let client = CLIENT.as_ref()?;
    for server in ["223.5.5.5", "1.12.12.12"] {
        let url = format!("https://{server}/resolve?name={host}&type=1");
        let Ok(resp) = client.get(&url).send().await else { continue };
        let Ok(json) = resp.json::<serde_json::Value>().await else { continue };
        let addrs = parse_doh(&json);
        if !addrs.is_empty() {
            return Some(addrs);
        }
    }
    None
}

/// 取 Answer 里的 A 记录（type 1），跳过 CNAME
fn parse_doh(json: &serde_json::Value) -> Vec<SocketAddr> {
    json["Answer"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["type"] == 1)
        .filter_map(|a| a["data"].as_str()?.parse::<std::net::IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_baidu_hosts_and_parses_doh() {
        assert!(is_baidu("passport.baidu.com"));
        assert!(is_baidu("d.pcs.baidu.com"));
        assert!(!is_baidu("notbaidu.com"));
        assert!(!is_baidu("example.com"));
        let json: serde_json::Value = serde_json::from_str(
            r#"{"Status":0,"Answer":[{"type":5,"data":"passport.n.shifen.com."},{"type":1,"data":"180.97.108.49"},{"type":1,"data":"180.97.108.144"}]}"#,
        )
        .unwrap();
        let got: Vec<String> = parse_doh(&json).iter().map(|a| a.ip().to_string()).collect();
        assert_eq!(got, ["180.97.108.49", "180.97.108.144"]);
    }

    #[tokio::test]
    async fn resolves_and_caches() {
        let r = CachedResolver::default();
        r.put("example.invalid".into(), vec!["1.2.3.4:0".parse().unwrap()]);
        let (fresh, addrs) = r.get("example.invalid").unwrap();
        assert!(fresh);
        assert_eq!(addrs[0].ip().to_string(), "1.2.3.4");
        // 缓存命中不走真实 DNS（.invalid 永远解析不到）
        let got: Vec<_> = r.resolve("example.invalid".parse().unwrap()).await.unwrap().collect();
        assert_eq!(got.len(), 1);
    }
}
