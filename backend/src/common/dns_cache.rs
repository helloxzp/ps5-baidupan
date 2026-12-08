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

#[cfg(test)]
mod tests {
    use super::*;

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
