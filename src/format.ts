// Display formatting for dates, sizes and durations, in the active language.
import type { Granularity } from "./api";
import { currentLocale, t } from "./i18n";

export function formatDate(value: string | null | undefined) {
  if (!value) {
    return "";
  }
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) {
    return value;
  }
  return new Intl.DateTimeFormat(currentLocale(), { dateStyle: "medium", timeStyle: "short" }).format(date);
}

/** Label of a timeline group key (`YYYY`, `YYYY-MM` or `YYYY-MM-DD`). */
export function formatGroupLabel(key: string, granularity: Granularity) {
  const [year, month, day] = key.split("-").map(Number);
  if (!year) {
    return t("common.unknownDate");
  }
  if (granularity === "year") {
    return String(year);
  }
  const date = new Date(year, (month || 1) - 1, day || 1);
  const options: Intl.DateTimeFormatOptions =
    granularity === "month"
      ? { month: "long", year: "numeric" }
      : { weekday: "long", month: "long", day: "numeric", year: "numeric" };
  const label = new Intl.DateTimeFormat(currentLocale(), options).format(date);
  // French month and weekday names are lower case; titles start with a capital.
  return label.charAt(0).toLocaleUpperCase(currentLocale()) + label.slice(1);
}

/** File size with localized units (e.g. "1.8 MB", "1,8 Mo"). */
export function formatFileSize(bytes: number | null | undefined) {
  if (!bytes) {
    return t("common.unknown");
  }
  const units = ["byte", "kilobyte", "megabyte", "gigabyte"] as const;
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return new Intl.NumberFormat(currentLocale(), {
    style: "unit",
    unit: units[unit],
    unitDisplay: "short",
    maximumFractionDigits: unit === 0 ? 0 : 1,
  }).format(value);
}

export function formatDuration(seconds: number | null | undefined) {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds)) {
    return "";
  }
  const total = Math.round(seconds);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = String(total % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${secs}` : `${minutes}:${secs}`;
}

/** `YYYY-MM-DDTHH:mm` in local time, for `<input type="datetime-local">`. */
export function toLocalInputValue(value: string | null | undefined) {
  const date = value ? new Date(value) : new Date();
  if (Number.isNaN(date.getTime())) {
    return "";
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** RFC 3339 with the local UTC offset, from a `datetime-local` value. */
export function fromLocalInputValue(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) {
    return null;
  }
  const pad = (n: number) => String(Math.abs(n)).padStart(2, "0");
  const offset = -date.getTimezoneOffset();
  const sign = offset >= 0 ? "+" : "-";
  return `${value.length === 16 ? `${value}:00` : value}${sign}${pad(Math.trunc(offset / 60))}:${pad(offset % 60)}`;
}
