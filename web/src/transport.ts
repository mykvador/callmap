export class NotFound extends Error {}

export async function get<T>(path: string): Promise<T> {
  const res = await fetch(`api/${path}`);
  if (res.status === 404) throw new NotFound(path);
  if (!res.ok) throw new Error(`${res.status} ${await res.text()}`);
  return res.json();
}
