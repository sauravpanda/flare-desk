import type { Quote } from "./text-actions";

/**
 * Sentences of the user's text, as they are: a stranger wrote them, so they are
 * never read as Markdown.
 */
export function Quotes({
  quotes,
  className,
}: {
  quotes: Quote[];
  className?: string;
}) {
  return (
    <ul className={className}>
      {quotes.map(({ text, items }, at) => (
        <li key={at}>
          {text}
          {items.length > 0 && (
            <ul>
              {items.map((item, at) => (
                <li key={at}>{item}</li>
              ))}
            </ul>
          )}
        </li>
      ))}
    </ul>
  );
}
