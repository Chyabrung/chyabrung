import { api, refresh } from "chyabrung";
import { useState } from "react";

export default function Add({ url, "it's": odd }: { url: string; "it's": string }) {
  const [title, setTitle] = useState("");
  const [error, setError] = useState("");

  async function save(event: React.FormEvent) {
    event.preventDefault();
    try {
      await api.post(url, { title });
      setTitle("");
      setError("");
      refresh();
    } catch (e: any) {
      setError(e.fields.title?.[0] ?? e.message);
    }
  }

  return (
    <form onSubmit={save} data-odd={odd}>
      <input id="new" value={title} onChange={(e) => setTitle(e.target.value)} />
      <button id="save">Save</button>
      <p id="wrong">{error}</p>
    </form>
  );
}
