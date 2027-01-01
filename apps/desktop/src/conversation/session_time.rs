use std::time::{SystemTime, UNIX_EPOCH};

/// Format an OpenCode update timestamp relative to the same clock for every row.
pub fn relative_time(updated_at: &str, now: SystemTime) -> Option<String> {
  let (date, time) = updated_at.split_once('T')?;
  let updated = days_since_epoch(date)? * 86_400 + utc_seconds(time)?;
  let now = i64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
  let age = now.saturating_sub(updated);
  Some(match age {
    ..60 => "just now".into(),
    60..3600 => format!("{}m ago", age / 60),
    3600..86_400 => format!("{}h ago", age / 3600),
    86_400..604_800 => format!("{}d ago", age / 86_400),
    _ => date.to_owned(),
  })
}

fn number(value: &str, width: usize) -> Option<i64> {
  if value.len() != width || !value.bytes().all(|b| b.is_ascii_digit()) {
    return None;
  }
  value.parse().ok()
}

fn days_since_epoch(date: &str) -> Option<i64> {
  let (year, rest) = date.split_once('-')?;
  let (month, day) = rest.split_once('-')?;
  let year = number(year, 4)?;
  let month = usize::try_from(number(month, 2)?).ok()?.checked_sub(1)?;
  let day = number(day, 2)?;
  let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
  let february = if leap { 29 } else { 28 };
  let months = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  if year == 0 || !(1..=*months.get(month)?).contains(&day) {
    return None;
  }
  let leap_days = |y: i64| y / 4 - y / 100 + y / 400;
  let days = (year - 1970) * 365 + leap_days(year - 1) - leap_days(1969);
  Some(days + months[..month].iter().sum::<i64>() + day - 1)
}

fn hours_minutes(value: &str) -> Option<i64> {
  let (hour, minute) = value.split_once(':')?;
  let hour = number(hour, 2)?;
  let minute = number(minute, 2)?;
  (hour < 24 && minute < 60).then_some(hour * 3600 + minute * 60)
}

// ACP uses ISO 8601. OpenCode sends fractional UTC seconds, but an explicit
// offset can put a timestamp on the previous or next UTC day.
fn utc_seconds(time: &str) -> Option<i64> {
  let (time, offset) = if let Some(time) = time.strip_suffix('Z') {
    (time, 0)
  } else {
    let (time, zone) = time.split_at(time.find(['+', '-'])?);
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    (time, sign * hours_minutes(&zone[1..])?)
  };
  let (clock, seconds) = time.rsplit_once(':')?;
  let seconds = if let Some((whole, fraction)) = seconds.split_once('.') {
    if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
      return None;
    }
    whole
  } else {
    seconds
  };
  let seconds = number(seconds, 2)?;
  (seconds < 60).then_some(hours_minutes(clock)? + seconds - offset)
}

#[cfg(test)]
mod tests {
  use std::time::{Duration, UNIX_EPOCH};

  use super::relative_time;

  #[test]
  fn relative_time_uses_elapsed_minutes_hours_days_and_then_the_date() {
    let now = UNIX_EPOCH + Duration::from_secs(1_709_251_200); // 2024-03-01 00:00 UTC
    for (timestamp, expected) in [
      ("2024-03-01T00:00:01Z", "just now"),
      ("2024-02-29T23:59:01.123Z", "just now"),
      ("2024-02-29T23:59:00Z", "1m ago"),
      ("2024-03-01T00:55:00+01:00", "5m ago"),
      ("2024-02-29T18:00:00-03:00", "3h ago"),
      ("2024-02-28T00:00:00Z", "2d ago"),
      ("2024-02-23T00:00:00Z", "2024-02-23"),
      ("2023-12-31T23:59:59Z", "2023-12-31"),
    ] {
      assert_eq!(
        relative_time(timestamp, now).as_deref(),
        Some(expected),
        "{timestamp}"
      );
    }
  }

  #[test]
  fn malformed_timestamps_have_no_time_label() {
    for timestamp in [
      "",
      "invalid",
      "2023-02-29T00:00:00Z",
      "2024-01-01T12:60:00Z",
    ] {
      assert_eq!(relative_time(timestamp, UNIX_EPOCH), None);
    }
  }
}
