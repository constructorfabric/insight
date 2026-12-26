export const PATH_PARAMS_ALLOWED_CHARACTERS = ["/"] as never;

export function encodePathValue(value: string): string {
  return encodeURIComponent(value).replaceAll("%2F", "/").replaceAll("%2f", "/");
}

export function decodePathValue(value: string): string {
  try {
    return value
      .split("/")
      .map((part) => decodeURIComponent(part))
      .join("/");
  } catch {
    return value;
  }
}
