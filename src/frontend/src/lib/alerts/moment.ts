const TIME = /^(\d{2}):(\d{2})$/;

function pad(value: number): string {
  return String(value).padStart(2, "0");
}

export function momentParts(
  value: unknown
): { day: string; time: string } | undefined {
  if (typeof value !== "string") return undefined;
  const at = new Date(value);
  if (Number.isNaN(at.getTime()) || !/T|\s/.test(value)) return undefined;

  return {
    day: `${at.getUTCFullYear()}-${pad(at.getUTCMonth() + 1)}-${pad(at.getUTCDate())}`,
    time: `${pad(at.getUTCHours())}:${pad(at.getUTCMinutes())}`,
  };
}

export function momentText(day: string, time: string): string {
  return `${day}T${time}:00Z`;
}

export function isTime(text: string): boolean {
  const read = TIME.exec(text);
  return read !== null && Number(read[1]) < 24 && Number(read[2]) < 60;
}

export function momentToWrite(day: string, time: string): string | null {
  return day === "" || !isTime(time) ? null : momentText(day, time);
}
