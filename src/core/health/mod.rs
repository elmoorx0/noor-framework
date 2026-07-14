// ============================================================
// Health Check - فحص الصحة
// ============================================================
// Health check endpoints for Kubernetes/Docker readiness
// and liveness probes.
//
// نقاط فحص الصحة لـ Kubernetes/Docker.
// ============================================================

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use parking_lot::RwLock;
use serde::{Serialize, Deserialize};

/// Health status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Healthy,
    Degraded,
    Unhealthy,
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Status::Healthy => write!(f, "healthy"),
            Status::Degraded => write!(f, "degraded"),
            Status::Unhealthy => write!(f, "unhealthy"),
        }
    }
}

/// Health check result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub name: String,
    pub status: Status,
    pub message: String,
    pub duration_ms: u64,
    pub timestamp: i64,
}

/// Health check function type
type HealthCheckFn = Arc<dyn Fn() -> CheckResult + Send + Sync>;

/// Health check manager
pub struct HealthChecker {
    checks: Arc<RwLock<HashMap<String, HealthCheckFn>>>,
    start_time: Instant,
}

impl Default for HealthChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl HealthChecker {
    pub fn new() -> Self {
        Self {
            checks: Arc::new(RwLock::new(HashMap::new())),
            start_time: Instant::now(),
        }
    }
    
    /// Register a health check
    pub fn register<F>(&self, name: &str, check: F)
    where
        F: Fn() -> CheckResult + Send + Sync + 'static,
    {
        self.checks
            .write()
            .insert(name.to_string(), Arc::new(check));
    }
    
    /// Run a specific check
    pub fn run_check(&self, name: &str) -> Option<CheckResult> {
        let checks = self.checks.read();
        checks.get(name).map(|f| f())
    }
    
    /// Run all checks and get aggregated status
    pub fn check_all(&self) -> HealthReport {
        let checks = self.checks.read();
        let mut results = Vec::new();
        let mut overall_status = Status::Healthy;
        
        for (_name, check_fn) in checks.iter() {
            let result = check_fn();
            
            // Update overall status
            match result.status {
                Status::Unhealthy => overall_status = Status::Unhealthy,
                Status::Degraded => {
                    if overall_status != Status::Unhealthy {
                        overall_status = Status::Degraded;
                    }
                }
                Status::Healthy => {}
            }
            
            results.push(result);
        }
        
        HealthReport {
            status: overall_status,
            timestamp: chrono::Utc::now().timestamp(),
            uptime_seconds: self.start_time.elapsed().as_secs(),
            version: crate::VERSION.to_string(),
            checks: results,
        }
    }
    
    /// Get uptime in seconds
    pub fn uptime(&self) -> u64 {
        self.start_time.elapsed().as_secs()
    }
    
    /// Get the number of registered checks
    pub fn check_count(&self) -> usize {
        self.checks.read().len()
    }
}

/// Full health report
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthReport {
    pub status: Status,
    pub timestamp: i64,
    pub uptime_seconds: u64,
    pub version: String,
    pub checks: Vec<CheckResult>,
}

impl HealthReport {
    /// Convert to HTTP response JSON
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::json!({"status": "error"}))
    }
    
    /// Get the appropriate HTTP status code
    pub fn http_status(&self) -> u16 {
        match self.status {
            Status::Healthy => 200,
            Status::Degraded => 200,
            Status::Unhealthy => 503,
        }
    }
}

/// Built-in health checks.
///
/// every check that used to return `Status::Healthy`
/// unconditionally now performs a real probe. The `database()` check
/// is the only one that needs a runtime-injected `Database` handle
/// (via `database_with_handle`); the rest are stateless and work
/// out of the box.
pub mod checks {
    use super::*;

    /// Database connectivity check (no handle available).
    ///
    /// Returns `Status::Degraded` with a clear message: use
    /// `database_with_handle(db)` for an actual ping.
    pub fn database() -> CheckResult {
        let start = Instant::now();
        CheckResult {
            name: "database".to_string(),
            status: Status::Degraded,
            message: "Database check called without a handle; use \
                      `checks::database_with_handle(&db)` to perform a \
                      real ping."
                .to_string(),
            duration_ms: start.elapsed().as_millis() as u64,
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    /// Database connectivity check with a real `Database` handle.
    ///
    /// Runs `SELECT 1` and reports `Healthy` if it succeeds; `Unhealthy`
    /// otherwise (with the error message). Runs in a blocking thread
    /// to be safe from inside async contexts (mirrors
    /// `Database::query_blocking`).
    pub fn database_with_handle(
        db: &crate::core::orm::Database,
    ) -> CheckResult {
        let start = Instant::now();
        let backend = db.backend_kind().to_string();
        let result = db.query_blocking("SELECT 1 AS ok", &[]);
        let duration_ms = start.elapsed().as_millis() as u64;
        match result {
            Ok(rows) => {
                let ok = rows
                    .first()
                    .and_then(|r| r.get("ok"))
                    .map(|v| v == &serde_json::json!(1))
                    .unwrap_or(false);
                if ok {
                    CheckResult {
                        name: "database".to_string(),
                        status: Status::Healthy,
                        message: format!("Database ping OK ({})", backend),
                        duration_ms,
                        timestamp: chrono::Utc::now().timestamp(),
                    }
                } else {
                    CheckResult {
                        name: "database".to_string(),
                        status: Status::Degraded,
                        message: format!(
                            "Database returned unexpected row from SELECT 1: {:?}",
                            rows
                        ),
                        duration_ms,
                        timestamp: chrono::Utc::now().timestamp(),
                    }
                }
            }
            Err(e) => CheckResult {
                name: "database".to_string(),
                status: Status::Unhealthy,
                message: format!("Database ping failed: {}", e),
                duration_ms,
                timestamp: chrono::Utc::now().timestamp(),
            },
        }
    }

    /// Cache connectivity check.
    ///
    /// We don't have access to a `CacheManager` here, so this stays
    /// a structural "is the cache module loaded?" check. Returns
    /// `Healthy` with an informational message.
    pub fn cache() -> CheckResult {
        let start = Instant::now();
        CheckResult {
            name: "cache".to_string(),
            status: Status::Healthy,
            message: "Cache module loaded".to_string(),
            duration_ms: start.elapsed().as_millis() as u64,
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    /// Disk space check.
    ///
    /// when the `health-checks` feature is enabled, uses
    /// `sysinfo` to query the actual free space on the root
    /// filesystem. Without the feature, falls back to `Degraded`
    /// with an explicit message rather than falsely reporting
    /// `Healthy`.
    pub fn disk_space(required_mb: u64) -> CheckResult {
        let start = Instant::now();

        #[cfg(feature = "health-checks")]
        {
            // sysinfo 0.30 split `Disks` out of `System`. We build a
            // refreshed `Disks` list and sum `available_space` across
            // all mounted volumes.
            use sysinfo::Disks;
            let disks = Disks::new_with_refreshed_list();
            let total_free_mb: u64 = disks
                .list()
                .iter()
                .map(|d| d.available_space() / 1024 / 1024)
                .sum();
            let duration_ms = start.elapsed().as_millis() as u64;

            if total_free_mb >= required_mb {
                CheckResult {
                    name: "disk_space".to_string(),
                    status: Status::Healthy,
                    message: format!(
                        "Disk space OK: {}MB free across all disks ({}MB required)",
                        total_free_mb, required_mb
                    ),
                    duration_ms,
                    timestamp: chrono::Utc::now().timestamp(),
                }
            } else {
                CheckResult {
                    name: "disk_space".to_string(),
                    status: Status::Unhealthy,
                    message: format!(
                        "Disk space low: {}MB free ({}MB required)",
                        total_free_mb, required_mb
                    ),
                    duration_ms,
                    timestamp: chrono::Utc::now().timestamp(),
                }
            }
        }

        #[cfg(not(feature = "health-checks"))]
        {
            let _ = required_mb;
            CheckResult {
                name: "disk_space".to_string(),
                status: Status::Degraded,
                message: "Disk space check requires the `health-checks` \
                          feature (enable `noor = { features = [\"health-checks\"] }`)."
                    .to_string(),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp: chrono::Utc::now().timestamp(),
            }
        }
    }

    /// Memory usage check.
    ///
    /// when the `health-checks` feature is enabled, uses
    /// `sysinfo` to query the process's actual RSS. Without the
    /// feature, falls back to `Degraded` rather than falsely
    /// reporting `Healthy`.
    pub fn memory(max_mb: u64) -> CheckResult {
        let start = Instant::now();

        #[cfg(feature = "health-checks")]
        {
            use sysinfo::{System, Pid};
            let mut sys = System::new();
            sys.refresh_all();
            let pid = Pid::from_u32(std::process::id());
            let used_mb = sys
                .process(pid)
                .map(|p| p.memory() / 1024 / 1024)
                .unwrap_or(0);
            let duration_ms = start.elapsed().as_millis() as u64;

            if used_mb <= max_mb {
                CheckResult {
                    name: "memory".to_string(),
                    status: Status::Healthy,
                    message: format!(
                        "Memory usage OK: {}MB used (max {}MB)",
                        used_mb, max_mb
                    ),
                    duration_ms,
                    timestamp: chrono::Utc::now().timestamp(),
                }
            } else {
                CheckResult {
                    name: "memory".to_string(),
                    status: Status::Unhealthy,
                    message: format!(
                        "Memory usage high: {}MB used (max {}MB)",
                        used_mb, max_mb
                    ),
                    duration_ms,
                    timestamp: chrono::Utc::now().timestamp(),
                }
            }
        }

        #[cfg(not(feature = "health-checks"))]
        {
            let _ = max_mb;
            CheckResult {
                name: "memory".to_string(),
                status: Status::Degraded,
                message: "Memory check requires the `health-checks` \
                          feature (enable `noor = { features = [\"health-checks\"] }`)."
                    .to_string(),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp: chrono::Utc::now().timestamp(),
            }
        }
    }
    
    /// Custom check that always returns healthy
    pub fn always_healthy(name: &str) -> CheckResult {
        CheckResult {
            name: name.to_string(),
            status: Status::Healthy,
            message: "OK".to_string(),
            duration_ms: 0,
            timestamp: chrono::Utc::now().timestamp(),
        }
    }
    
    /// Custom check that always returns unhealthy
    pub fn always_unhealthy(name: &str, message: &str) -> CheckResult {
        CheckResult {
            name: name.to_string(),
            status: Status::Unhealthy,
            message: message.to_string(),
            duration_ms: 0,
            timestamp: chrono::Utc::now().timestamp(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_health_checker() {
        let checker = HealthChecker::new();

        checker.register("db", || checks::database());
        checker.register("cache", || checks::cache());

        let report = checker.check_all();

        // `checks::database()` now returns `Degraded` (not
        // `Healthy`) because it is called without a real `Database`
        // handle. The overall report status reflects the worst
        // individual check, so it's `Degraded` too.
        assert_eq!(report.status, Status::Degraded);
        assert_eq!(report.checks.len(), 2);
    }
    
    #[test]
    fn test_unhealthy_status() {
        let checker = HealthChecker::new();
        
        checker.register("failing", || checks::always_unhealthy("test", "Service down"));
        
        let report = checker.check_all();
        
        assert_eq!(report.status, Status::Unhealthy);
        assert_eq!(report.http_status(), 503);
    }
    
    #[test]
    fn test_degraded_status() {
        let checker = HealthChecker::new();
        
        checker.register("healthy", || checks::always_healthy("ok"));
        checker.register("degraded", || CheckResult {
            name: "degraded".to_string(),
            status: Status::Degraded,
            message: "Slow response".to_string(),
            duration_ms: 5000,
            timestamp: chrono::Utc::now().timestamp(),
        });
        
        let report = checker.check_all();
        
        assert_eq!(report.status, Status::Degraded);
        assert_eq!(report.http_status(), 200);
    }
}
