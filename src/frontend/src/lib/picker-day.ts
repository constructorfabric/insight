const DAY = /^(\d{4})-(\d{2})-(\d{2})$/;

function pad(value: number): string {
  return String(value).padStart(2, "0");
}

// INVARIANT: the date picker works in local dates, so a UTC day is handed to
// it as local midnight of the same calendar day and read back by its local
// fields; the day never shifts with the viewer's time zone.
export function pickerDate(day: string): Date | undefined {
  const read = DAY.exec(day);
  if (!read) return undefined;

  return new Date(Number(read[1]), Number(read[2]) - 1, Number(read[3]));
}

export function pickedDay(date: Date): string {
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}
