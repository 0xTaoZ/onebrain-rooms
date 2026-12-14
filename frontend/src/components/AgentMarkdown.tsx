import React, { useMemo, type CSSProperties } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { openExternalUrlInDesktop } from "@/lib/openExternalUrl";

interface AgentMarkdownProps {
  content: string;
  fontSize?: number;
  /**
   * Render a Markdown file as written: no recipients are taken off the start
   * and nothing is trimmed, so a leading indented code block stays one.
   */
  source?: boolean;
}

interface AgentMarkdownParts {
  mentions: string[];
  markdown: string;
}

/**
 * Pull the recipients off the start of the reply. Only the first non-empty
 * line is addressing; an `@name` opening a later line is part of the text.
 */
export const extractAgentMarkdownParts = (
  content: string,
): AgentMarkdownParts => {
  const seenMentions = new Set<string>();
  const mentions: string[] = [];
  const lines = content.split(/\r?\n/);
  const firstLine = lines.findIndex((line) => line.trim() !== "");
  const markdown = lines
    .map((line, index) => {
      if (index !== firstLine) return line;
      const match = line.match(
        /^(\s*@[\p{L}\p{N}_-]+(?=\s|$)\s*)+/u,
      );
      if (!match) return line;

      for (const mention of
        match[0].match(/@[\p{L}\p{N}_-]+(?=\s|$)/gu) ?? []) {
        const key = mention.toLowerCase();
        if (!seenMentions.has(key)) {
          seenMentions.add(key);
          mentions.push(mention);
        }
      }

      return line.slice(match[0].length);
    })
    .join("\n")
    .trim();

  return { mentions, markdown };
};

/**
 * Mark put beside `**` by cjkFriendlyEmphasis and removed again after
 * parsing. A private-use character is neither whitespace nor punctuation, so
 * CommonMark treats it like a letter; unlike U+200B it does not occur in
 * normal text. Content that already holds one is left unmarked, so cleanup
 * never removes a character the author wrote.
 */
const EMPHASIS_MARK = "\ue000";
const EMPHASIS_MARK_ENCODED = "%EE%80%80";
/** Full-width punctuation, for the emphasis fix below. */
const CJK_PUNCTUATION_CLASS = "，。、；：！？）」』】〉》〕］｝（「『【〈《〔［｛";

interface MarkdownSegment {
  text: string;
  code: boolean;
}

/**
 * Split markdown into prose and fenced code blocks. A fence opens with three
 * or more backticks or tildes (up to three spaces of indent) and closes with
 * the same character, at least as many, and nothing else on the line; an
 * unclosed fence runs to the end, as in CommonMark.
 */
const splitFencedCode = (markdown: string): MarkdownSegment[] => {
  const segments: MarkdownSegment[] = [];
  let prose = "";
  let block = "";
  let fence: { char: string; length: number } | null = null;
  for (const line of markdown.split(/(?<=\n)/)) {
    const body = line.replace(/\r?\n$/, "");
    if (!fence) {
      const open = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(body);
      // A backtick fence's info string cannot contain a backtick.
      if (open && !(open[1][0] === "`" && open[2].includes("`"))) {
        if (prose) segments.push({ text: prose, code: false });
        prose = "";
        fence = { char: open[1][0], length: open[1].length };
        block = line;
      } else {
        prose += line;
      }
      continue;
    }
    block += line;
    const run = /^ {0,3}(`+|~+)[ \t]*$/.exec(body);
    if (run && run[1][0] === fence.char && run[1].length >= fence.length) {
      segments.push({ text: block, code: true });
      block = "";
      fence = null;
    }
  }
  if (fence) segments.push({ text: block, code: true });
  if (prose) segments.push({ text: prose, code: false });
  return segments;
};

/**
 * Parts of prose that must keep every character: code spans (any backtick
 * run), link destinations, reference definitions, autolinks and bare URLs.
 */
const PROTECTED_INLINE = new RegExp(
  [
    "(?<!`)(`+)(?!`)[\\s\\S]*?(?<!`)\\1(?!`)",
    "\\]\\([^)]*\\)",
    "^ {0,3}\\[[^\\]\\n]+\\]:[^\\n]*",
    "<[a-zA-Z][a-zA-Z0-9+.-]{1,31}:[^>\\s]*>",
    "(?:https?:\\/\\/|www\\.)[^\\s<]*",
  ].join("|"),
  "gmu",
);

/**
 * Let `**` and `__` work next to Chinese punctuation. CommonMark does not
 * close `**他說「好」。**接著` (the closing `**` follows punctuation and is
 * followed by a letter) nor open `文字**「引號」**` (the opening `**`
 * follows a letter and is followed by punctuation). A mark between the `**`
 * and the run fixes both; the punctuation rehype pass drops it again. Code,
 * link destinations and URLs are left alone.
 */
export const cjkFriendlyEmphasis = (markdown: string): string => {
  if (!/\*\*|__/.test(markdown) || markdown.includes(EMPHASIS_MARK)) return markdown;
  const punct = `[${CJK_PUNCTUATION_CLASS}]`;
  const closer = new RegExp(`(${punct})(\\*\\*|__)(?=[^\\s${CJK_PUNCTUATION_CLASS}*_])`, "gu");
  const opener = new RegExp(`([^\\s${CJK_PUNCTUATION_CLASS}*_\\\\])(\\*\\*|__)(?=${punct})`, "gu");
  const fix = (text: string) =>
    text
      .replace(closer, `$1${EMPHASIS_MARK}$2`)
      .replace(opener, `$1$2${EMPHASIS_MARK}`);
  const fixProse = (prose: string) => {
    let out = "";
    let last = 0;
    for (const match of prose.matchAll(PROTECTED_INLINE)) {
      const at = match.index ?? 0;
      out += fix(prose.slice(last, at)) + match[0];
      last = at + match[0].length;
    }
    return out + fix(prose.slice(last));
  };
  return splitFencedCode(markdown)
    .map((segment) => (segment.code ? segment.text : fixProse(segment.text)))
    .join("");
};

/** Full-width punctuation that carries its own half-width of space. */
const FULL_WIDTH_PUNCTUATION = new Set(
  Array.from("，。、；：！？）」』】〉》〕］｝（「『【〈《〔［｛"),
);

interface HastNode {
  type: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: HastNode[];
}

/** Marks whose space is on their right: trimming that side closes a pair. */
const CLOSING_PUNCTUATION = new Set(Array.from("，。、；：！？）」』】〉》〕］｝"));

/**
 * A half-width mark. Closing marks are tagged so bold can trim them with
 * letter-spacing; opening marks too, and `cross` marks a pair split by
 * markup, as in （**「甲」**）, where the second mark is in another element.
 */
const haltSpan = (char: string, cross = false): HastNode => ({
  type: "element",
  tagName: "span",
  properties: {
    className: CLOSING_PUNCTUATION.has(char)
      ? ["cjk-halt", "cjk-halt-close"]
      : cross
        ? ["cjk-halt", "cjk-halt-open", "cjk-halt-cross"]
        : ["cjk-halt", "cjk-halt-open"],
  },
  children: [{ type: "text", value: char }],
});

/**
 * Split a text into plain runs and half-width spans: a full-width mark
 * followed by another, as in ）： or 。」, is set half-width, so the pair
 * does not show a whole empty cell. Lone marks keep their full width.
 * `following` is the first character of the next text in the same block,
 * for a pair split by markup, as in **（甲）**：.
 */
export const splitAdjacentPunctuation = (
  text: string,
  following?: string,
): HastNode[] => {
  const chars = Array.from(text);
  const out: HastNode[] = [];
  let run = "";
  chars.forEach((char, index) => {
    const next = index + 1 < chars.length ? chars[index + 1] : following;
    if (
      next !== undefined &&
      FULL_WIDTH_PUNCTUATION.has(char) &&
      FULL_WIDTH_PUNCTUATION.has(next)
    ) {
      if (run) out.push({ type: "text", value: run });
      run = "";
      out.push(haltSpan(char, index + 1 === chars.length));
    } else {
      run += char;
    }
  });
  if (run) out.push({ type: "text", value: run });
  return out;
};

/** Elements that end a line of text: a pair never spans them. */
const BLOCK_TAGS = new Set([
  "p", "li", "ul", "ol", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote",
  "table", "thead", "tbody", "tr", "td", "th", "div", "dl", "dt", "dd", "hr",
]);
/** Elements whose text is left alone and that break a pair. */
const OPAQUE_TAGS = new Set(["code", "pre", "br", "img"]);

/**
 * Drop the marks cjkFriendlyEmphasis put beside `**`, everywhere: they are
 * never the author's (content holding one is not marked), so neither text,
 * code nor a link address keeps one.
 */
const stripEmphasisMarks = (node: HastNode) => {
  if (node.type === "text" && node.value?.includes(EMPHASIS_MARK)) {
    node.value = node.value.split(EMPHASIS_MARK).join("");
  }
  const properties = node.properties;
  if (properties) {
    for (const [key, value] of Object.entries(properties)) {
      if (typeof value === "string") {
        properties[key] = value
          .split(EMPHASIS_MARK).join("")
          .split(EMPHASIS_MARK_ENCODED).join("");
      }
    }
  }
  node.children?.forEach(stripEmphasisMarks);
};

const halveAdjacentPunctuation = (tree: HastNode) => {
  stripEmphasisMarks(tree);
  // First pass: for each text, the first character of the text after it in
  // the same block, across inline markup such as <strong> and <a>.
  const following = new Map<HastNode, string>();
  let previous: HastNode | null = null;
  const link = (node: HastNode) => {
    for (const child of node.children ?? []) {
      if (child.type === "text") {
        if (!child.value) continue;
        if (previous) following.set(previous, Array.from(child.value)[0]);
        previous = child;
      } else if (child.type === "element") {
        if (OPAQUE_TAGS.has(child.tagName ?? "")) {
          previous = null;
          continue;
        }
        const block = BLOCK_TAGS.has(child.tagName ?? "");
        if (block) previous = null;
        link(child);
        if (block) previous = null;
      }
    }
  };
  link(tree);

  const split = (node: HastNode) => {
    if (!node.children || OPAQUE_TAGS.has(node.tagName ?? "")) return;
    node.children = node.children.flatMap((child) => {
      if (child.type === "text" && child.value) {
        return splitAdjacentPunctuation(child.value, following.get(child));
      }
      split(child);
      return [child];
    });
  };
  split(tree);
};

/** Rehype plugin: half-width glyphs for adjacent full-width punctuation. */
const rehypeAdjacentPunctuation = () => (tree: HastNode) => {
  halveAdjacentPunctuation(tree);
};

const isExternalHref = (href: string): boolean =>
  /^[a-zA-Z][a-zA-Z\d+.-]*:/.test(href) && !href.startsWith("file://");

const markdownComponents: Components = {
  a({ href, children }) {
    const resolvedHref = typeof href === "string" ? href : "";
    const external = isExternalHref(resolvedHref);

    const handleClick = (event: React.MouseEvent<HTMLAnchorElement>) => {
      if (external && openExternalUrlInDesktop(resolvedHref)) {
        event.preventDefault();
      }
    };

    return (
      <a
        href={resolvedHref}
        target={external ? "_blank" : undefined}
        rel={external ? "noreferrer" : undefined}
        className="font-medium text-[var(--primary)] underline decoration-[var(--primary)]/40 underline-offset-2 transition hover:text-[var(--primary-hover)]"
        onClick={handleClick}
      >
        {children}
      </a>
    );
  },
  p({ children }) {
    return <p className="my-3 first:mt-0 last:mb-0">{children}</p>;
  },
  h1({ children }) {
    return (
      <h1 className="mb-2 mt-4 text-[1.35em] font-semibold leading-tight text-[var(--ink)] first:mt-0">
        {children}
      </h1>
    );
  },
  h2({ children }) {
    return (
      <h2 className="mb-1.5 mt-3.5 text-[1.22em] font-semibold leading-tight text-[var(--ink)] first:mt-0">
        {children}
      </h2>
    );
  },
  h3({ children }) {
    return (
      <h3 className="mb-1 mt-3 text-[1.12em] font-semibold leading-snug text-[var(--ink)] first:mt-0">
        {children}
      </h3>
    );
  },
  h4({ children }) {
    return (
      <h4 className="mb-1 mt-2.5 text-[1.04em] font-semibold leading-snug text-[var(--ink)] first:mt-0">
        {children}
      </h4>
    );
  },
  h5({ children }) {
    return (
      <h5 className="mb-1 mt-2 text-[0.96em] font-semibold leading-snug text-[var(--ink)] first:mt-0">
        {children}
      </h5>
    );
  },
  h6({ children }) {
    return (
      <h6 className="mb-1 mt-2 text-[0.9em] font-semibold uppercase leading-snug tracking-normal text-[var(--ink-subtle)] first:mt-0">
        {children}
      </h6>
    );
  },
  ul({ children }) {
    return <ul className="my-2 list-disc space-y-1 pl-5">{children}</ul>;
  },
  ol({ children }) {
    return <ol className="my-2 list-decimal space-y-1 pl-5">{children}</ol>;
  },
  li({ children }) {
    return (
      <li className="pl-1 marker:text-[var(--ink-tertiary)] [&>p]:my-0">
        {children}
      </li>
    );
  },
  blockquote({ children }) {
    return (
      <blockquote className="my-2 border-l border-[var(--hairline-strong)] pl-3 text-[0.98em] text-[var(--ink-subtle)]">
        {children}
      </blockquote>
    );
  },
  code({ children }) {
    return (
      <code className="break-words rounded bg-[var(--mono-bg)] px-[0.2em] py-0 font-mono text-[0.85em] font-normal text-[var(--ink)] [-webkit-box-decoration-break:clone] [box-decoration-break:clone] [overflow-wrap:anywhere]">
        {children}
      </code>
    );
  },
  pre({ children }) {
    return (
      <pre className="my-2 max-w-full overflow-x-auto rounded-md border border-[var(--hairline)] bg-[var(--surface-1)] p-3 font-mono text-[0.92em] leading-relaxed text-[var(--ink-muted)] [&_code]:border-0 [&_code]:bg-transparent [&_code]:p-0 [&_code]:text-inherit">
        {children}
      </pre>
    );
  },
  table({ children }) {
    return (
      <div className="my-2 max-w-full overflow-x-auto rounded-md border border-[var(--hairline)]">
        <table className="w-full border-collapse text-left text-[0.95em]">
          {children}
        </table>
      </div>
    );
  },
  th({ children }) {
    return (
      <th className="border-b border-[var(--hairline)] bg-[var(--surface-1)] px-2 py-1 font-semibold text-[var(--ink)]">
        {children}
      </th>
    );
  },
  td({ children }) {
    return (
      <td className="border-t border-[var(--hairline)] px-2 py-1">
        {children}
      </td>
    );
  },
  hr() {
    return <hr className="my-3 border-[var(--hairline)]" />;
  },
};

export const AgentMarkdown: React.FC<AgentMarkdownProps> = ({
  content,
  fontSize = 14,
  source = false,
}) => {
  const parts = useMemo(() => {
    const extracted: AgentMarkdownParts = source
      ? { mentions: [], markdown: content }
      : extractAgentMarkdownParts(content);
    return { ...extracted, markdown: cjkFriendlyEmphasis(extracted.markdown) };
  }, [content, source]);
  const markdownStyle = useMemo<CSSProperties>(
    () => ({ fontSize: `${fontSize}px` }),
    [fontSize],
  );

  if (!parts.markdown && parts.mentions.length === 0) return null;

  return (
    <div
      className="min-w-0 max-w-full break-words leading-relaxed text-[var(--ink-body,var(--ink))] [text-autospace:normal] select-text"
      style={markdownStyle}
    >
      {parts.mentions.length > 0 && (
        <div className="mb-1 flex flex-wrap gap-1">
          {parts.mentions.map((mention) => (
            <span
              key={mention.toLowerCase()}
              data-agent-mention={mention}
              className="font-mono font-semibold text-[var(--primary)]"
            >
              {mention}
            </span>
          ))}
        </div>
      )}
      {parts.markdown && (
        <ReactMarkdown
          components={markdownComponents}
          remarkPlugins={[remarkGfm]}
          rehypePlugins={[rehypeAdjacentPunctuation]}
        >
          {parts.markdown}
        </ReactMarkdown>
      )}
    </div>
  );
};
