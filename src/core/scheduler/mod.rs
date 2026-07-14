// ============================================================
// Scheduler Module - المجدول
// ============================================================
// Cron-like task scheduling for periodic jobs.
// Supports cron expressions and simple intervals.
//
// جدولة المهام الدورية مثل cron.
// ============================================================

use std::sync::Arc;
use std::time::Duration;
use parking_lot::RwLock;
use serde::{Serialize, Deserialize};

/// Task type
/// نوع المهمة
pub type ScheduledTask = Arc<dyn Fn() -> crate::NoorResult<()> + Send + Sync>;

/// Schedule frequency
/// تكرار الجدولة
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Schedule {
    /// Every N seconds
    EverySeconds(u64),
    /// Every N minutes
    EveryMinutes(u64),
    /// Every N hours
    EveryHours(u64),
    /// Daily at specific hour:minute
    Daily { hour: u32, minute: u32 },
    /// Weekly at specific day:hour:minute
    Weekly { day: u32, hour: u32, minute: u32 },
    /// Monthly at specific day:hour:minute
    Monthly { day: u32, hour: u32, minute: u32 },
    /// Cron expression (simplified: "minute hour day month weekday")
    Cron(String),
}

/// A scheduled job
/// مهمة مجدولة
struct ScheduledJob {
    name: String,
    schedule: Schedule,
    task: ScheduledTask,
    last_run: Option<i64>,
    next_run: i64,
    enabled: bool,
}

/// Task scheduler
/// مجدول المهام
pub struct Scheduler {
    jobs: Arc<RwLock<Vec<ScheduledJob>>>,
    running: Arc<RwLock<bool>>,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    pub fn new() -> Self {
        Self {
            jobs: Arc::new(RwLock::new(Vec::new())),
            running: Arc::new(RwLock::new(false)),
        }
    }
    
    /// Schedule a task
    /// جدولة مهمة
    pub fn schedule(&self, name: &str, schedule: Schedule, task: ScheduledTask) -> &Self {
        let next_run = Self::calculate_next_run(&schedule, None);
        
        self.jobs.write().push(ScheduledJob {
            name: name.to_string(),
            schedule,
            task,
            last_run: None,
            next_run,
            enabled: true,
        });
        
        self
    }
    
    /// Run a task every minute
    pub fn every_minute(&self, name: &str, task: ScheduledTask) -> &Self {
        self.schedule(name, Schedule::EveryMinutes(1), task)
    }
    
    /// Run a task every N minutes
    pub fn every_n_minutes(&self, name: &str, minutes: u64, task: ScheduledTask) -> &Self {
        self.schedule(name, Schedule::EveryMinutes(minutes), task)
    }
    
    /// Run a task every hour
    pub fn hourly(&self, name: &str, task: ScheduledTask) -> &Self {
        self.schedule(name, Schedule::EveryHours(1), task)
    }
    
    /// Run a task daily at specific time
    pub fn daily_at(&self, name: &str, hour: u32, minute: u32, task: ScheduledTask) -> &Self {
        self.schedule(name, Schedule::Daily { hour, minute }, task)
    }
    
    /// Run a task weekly
    pub fn weekly(&self, name: &str, day: u32, hour: u32, minute: u32, task: ScheduledTask) -> &Self {
        self.schedule(name, Schedule::Weekly { day, hour, minute }, task)
    }
    
    /// Disable a scheduled task
    pub fn disable(&self, name: &str) {
        let mut jobs = self.jobs.write();
        if let Some(job) = jobs.iter_mut().find(|j| j.name == name) {
            job.enabled = false;
        }
    }
    
    /// Enable a scheduled task
    pub fn enable(&self, name: &str) {
        let mut jobs = self.jobs.write();
        if let Some(job) = jobs.iter_mut().find(|j| j.name == name) {
            job.enabled = true;
        }
    }
    
    /// Remove a scheduled task
    pub fn remove(&self, name: &str) {
        self.jobs.write().retain(|j| j.name != name);
    }
    
    /// Check for and run due tasks
    /// فحص وتشغيل المهام المستحقة
    pub fn run_due(&self) -> crate::NoorResult<usize> {
        let now = chrono::Utc::now().timestamp();
        let mut run_count = 0;
        
        let mut jobs = self.jobs.write();
        
        for job in jobs.iter_mut() {
            if !job.enabled {
                continue;
            }
            
            if now >= job.next_run {
                // Run the task
                if let Err(e) = (job.task)() {
                    tracing::error!("Scheduled task '{}' failed: {}", job.name, e);
                } else {
                    tracing::debug!("Scheduled task '{}' completed", job.name);
                }
                
                job.last_run = Some(now);
                job.next_run = Self::calculate_next_run(&job.schedule, Some(now));
                run_count += 1;
            }
        }
        
        Ok(run_count)
    }
    
    /// Start the scheduler (blocks current thread)
    /// تشغيل المجدول (يحجب الخيط الحالي)
    pub fn start(&self, check_interval_secs: u64) {
        *self.running.write() = true;
        
        let running = self.running.clone();
        let jobs = self.jobs.clone();
        
        std::thread::spawn(move || {
            while *running.read() {
                let now = chrono::Utc::now().timestamp();
                
                let mut jobs = jobs.write();
                for job in jobs.iter_mut() {
                    if !job.enabled {
                        continue;
                    }
                    
                    if now >= job.next_run {
                        if let Err(e) = (job.task)() {
                            tracing::error!("Scheduled task '{}' failed: {}", job.name, e);
                        }
                        
                        job.last_run = Some(now);
                        job.next_run = Self::calculate_next_run(&job.schedule, Some(now));
                    }
                }
                drop(jobs);
                
                std::thread::sleep(Duration::from_secs(check_interval_secs));
            }
        });
    }
    
    /// Stop the scheduler
    pub fn stop(&self) {
        *self.running.write() = false;
    }
    
    /// Calculate the next run timestamp
    pub fn calculate_next_run(schedule: &Schedule, last_run: Option<i64>) -> i64 {
        let now = chrono::Utc::now();
        let base = last_run
            .and_then(chrono::DateTime::from_timestamp_secs)
            .unwrap_or(now);

        match schedule {
            Schedule::EverySeconds(secs) => base.timestamp() + *secs as i64,
            Schedule::EveryMinutes(mins) => base.timestamp() + (mins * 60) as i64,
            Schedule::EveryHours(hours) => base.timestamp() + (hours * 3600) as i64,
            Schedule::Daily { hour, minute } => {
                // `and_hms_opt` returns `None` for invalid
                // hour/minute (e.g. hour=25). The old code `.unwrap()`-ed,
                // which would panic and kill the scheduler thread. Now we
                // clamp the values and fall back to "next round minute"
                // if the inputs are bad.
                let h = hour.min(&23);
                let m = minute.min(&59);
                let mut next = base
                    .date_naive()
                    .and_hms_opt(*h, *m, 0)
                    .unwrap_or_else(|| base.naive_utc() + chrono::Duration::minutes(1));
                if next <= base.naive_utc() {
                    next = next + chrono::Duration::days(1);
                }
                next.and_utc().timestamp()
            }
            Schedule::Weekly { day, hour, minute } => {
                let h = hour.min(&23);
                let m = minute.min(&59);
                let mut next = base
                    .date_naive()
                    .and_hms_opt(*h, *m, 0)
                    .unwrap_or_else(|| base.naive_utc() + chrono::Duration::minutes(1));
                let current_weekday = base.weekday().num_days_from_monday();
                // clamp day to 0..=6 (Monday=0 .. Sunday=6).
                let target_weekday = (*day).min(6);

                let days_ahead = if target_weekday > current_weekday {
                    target_weekday - current_weekday
                } else if target_weekday < current_weekday {
                    7 - (current_weekday - target_weekday)
                } else if next <= base.naive_utc() {
                    7
                } else {
                    0
                };

                next = next + chrono::Duration::days(days_ahead as i64);
                next.and_utc().timestamp()
            }
            Schedule::Monthly { day, hour, minute } => {
                // `with_month` and `with_day` can both return
                // `None` (e.g. `with_day(31)` on February). The old
                // code `.unwrap()`-ed all three calls, which would
                // panic on any month that doesn't have the requested
                // day. Now we fall back gracefully: if the requested
                // day doesn't exist in the target month, we use the
                // last day of that month.
                let base_date = base.date_naive();
                let next_month = if base_date.month() == 12 {
                    base_date.with_month(1)
                } else {
                    base_date.with_month(base_date.month() + 1)
                };
                let next_month = match next_month {
                    Some(d) => d,
                    None => {
                        tracing::error!(
                            "Monthly schedule: failed to advance month; \
                             falling back to +30 days"
                        );
                        return base.timestamp() + 30 * 86400;
                    }
                };

                // Clamp day to the last valid day of the target month.
                let last_day_of_month = days_in_month(next_month.year(), next_month.month());
                let clamped_day = (*day).min(last_day_of_month).max(1);
                let next = next_month
                    .with_day(clamped_day)
                    .and_then(|d| d.and_hms_opt(*hour, *minute, 0));
                match next {
                    Some(n) => n.and_utc().timestamp(),
                    None => {
                        tracing::error!(
                            "Monthly schedule: invalid hour/minute \
                             ({}, {}); falling back to +30 days",
                            hour, minute
                        );
                        base.timestamp() + 30 * 86400
                    }
                }
            }
            Schedule::Cron(_expr) => {
                // parse the cron expression and find the next
                // firing time after `base`. Previously this branch just
                // returned `base + 60s` regardless of the expression,
                // which would cause a `0 */6 * * *` job to fire every
                // minute instead of every 6 hours.
                #[cfg(feature = "cron-parser")]
                {
                    match Self::next_cron_run(_expr, base) {
                        Ok(next_ts) => next_ts,
                        Err(e) => {
                            tracing::error!(
                                expr = _expr,
                                error = %e,
                                "invalid cron expression; falling back to \
                                 +60s. Fix the expression or disable the \
                                 job."
                            );
                            base.timestamp() + 60
                        }
                    }
                }
                #[cfg(not(feature = "cron-parser"))]
                {
                    tracing::warn!(
                        expr = _expr,
                        "Cron schedule used but the `cron-parser` feature is \
                         disabled; defaulting to +60s. Enable \
                         `noor = { features = [\"cron-parser\"] }` for real \
                         cron parsing."
                    );
                    base.timestamp() + 60
                }
            }
        }
    }
    
    /// List all scheduled jobs
    pub fn list_jobs(&self) -> Vec<(String, bool, Option<i64>, i64)> {
        self.jobs
            .read()
            .iter()
            .map(|j| (j.name.clone(), j.enabled, j.last_run, j.next_run))
            .collect()
    }

    /// Compute the next firing time of a 5-field cron expression after
    /// `base`. Requires the `cron-parser` feature.
    ///
    /// Field order: `minute hour day-of-month month day-of-week`
    /// (standard Vixie cron). Seconds are not supported.
    #[cfg(feature = "cron-parser")]
    fn next_cron_run(expr: &str, _base: chrono::DateTime<chrono::Utc>) -> crate::NoorResult<i64> {
        use cron::Schedule;
        // The `cron` crate expects expressions with 6 or 7 fields
        // (sec min hour day month dow [year]). We prepend `0 ` so a
        // 5-field Vixie-cron expression like `0 */6 * * *` becomes
        // `0 0 */6 * * *` (fire at second 0 of minute 0 of every 6th
        // hour). This keeps the framework's API ergonomic for users
        // who are used to standard cron syntax.
        let full_expr = format!("0 {}", expr);
        let schedule: Schedule = full_expr
            .parse()
            .map_err(|e| crate::NoorError::Internal(format!(
                "cron parse error for `{}` (extended to `{}`): {}", expr, full_expr, e
            )))?;
        let next = schedule
            .upcoming(chrono::Utc)
            .next()
            .ok_or_else(|| crate::NoorError::Internal(format!(
                "cron expression `{}` has no future firing time", expr
            )))?;
        Ok(next.timestamp())
    }
}

/// Return the number of days in the given (year, month) pair.
///
/// Used by `calculate_next_run` for the `Monthly` schedule to clamp
/// the requested day to the last valid day of the target month
/// (e.g. `day=31` on February becomes 28 or 29). Without this, the
///unwrap()` would panic on shorter months.
fn days_in_month(year: i32, month: u32) -> u32 {
    // January, March, May, July, August, October, December → 31 days
    // April, June, September, November → 30 days
    // February → 28 (or 29 in leap years)
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            // Leap year rule: divisible by 4, except centuries which
            // must be divisible by 400.
            let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if is_leap { 29 } else { 28 }
        }
        _ => 30, // unreachable for valid months
    }
}

use chrono::Datelike;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    
    #[test]
    fn test_schedule_every_minute() {
        let scheduler = Scheduler::new();
        let counter = Arc::new(AtomicUsize::new(0));
        
        let counter_clone = counter.clone();
        scheduler.every_minute("test_task", Arc::new(move || {
            counter_clone.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }));
        
        let jobs = scheduler.list_jobs();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].0, "test_task");
    }
    
    #[test]
    fn test_calculate_next_run() {
        let schedule = Schedule::EveryMinutes(5);
        let next = Scheduler::calculate_next_run(&schedule, None);
        let now = chrono::Utc::now().timestamp();
        assert!(next > now);
    }

    // Edge case tests for scheduler.

    #[test]
    fn test_monthly_schedule_does_not_panic_on_invalid_day() {
        // February has 28/29 days — requesting day 31 used to panic.
        let schedule = Schedule::Monthly { day: 31, hour: 12, minute: 0 };
        let next = Scheduler::calculate_next_run(&schedule, None);
        // Just verify we get a sane timestamp in the future.
        let now = chrono::Utc::now().timestamp();
        assert!(next > now, "monthly schedule should return a future timestamp");
    }

    #[test]
    fn test_daily_schedule_clamps_invalid_hour() {
        // Hour 25 is invalid; the old code would panic via `and_hms_opt(...).unwrap()`.
        let schedule = Schedule::Daily { hour: 25, minute: 99 };
        let next = Scheduler::calculate_next_run(&schedule, None);
        let now = chrono::Utc::now().timestamp();
        assert!(next > now, "daily schedule with invalid hour should still return a future timestamp");
    }

    #[test]
    fn test_weekly_schedule_clamps_invalid_day() {
        // Day 9 is out of range (0..=6); old code would not panic here
        // but would compute a nonsense `days_ahead`. Verify we still
        // get a future timestamp.
        let schedule = Schedule::Weekly { day: 9, hour: 3, minute: 30 };
        let next = Scheduler::calculate_next_run(&schedule, None);
        let now = chrono::Utc::now().timestamp();
        assert!(next > now, "weekly schedule with out-of-range day should still return a future timestamp");
    }

    #[test]
    fn test_days_in_month_helper() {
        assert_eq!(days_in_month(2024, 1), 31);
        assert_eq!(days_in_month(2024, 2), 29);  // 2024 is a leap year
        assert_eq!(days_in_month(2023, 2), 28);  // 2023 is not
        assert_eq!(days_in_month(2024, 4), 30);
        assert_eq!(days_in_month(2024, 12), 31);
        assert_eq!(days_in_month(1900, 2), 28);  // century non-leap
        assert_eq!(days_in_month(2000, 2), 29);  // century leap (÷ 400)
    }
}
