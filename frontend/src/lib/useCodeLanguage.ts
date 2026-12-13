import { useEffect, useState } from 'react';
import type { Extension } from '@codemirror/state';
import { languages } from '@codemirror/language-data';

type LanguageDescription = (typeof languages)[number];

/** The CodeMirror language for a file name, or null when none is known. */
export const findCodeLanguage = (path: string): LanguageDescription | null => {
  const fileName = path.split(/[\\/]/).at(-1) ?? path;
  const lowerFileName = fileName.toLowerCase();
  return (
    languages.find(
      (language) =>
        language.filename?.test(fileName) ||
        language.extensions.some((extension) =>
          lowerFileName.endsWith(`.${extension.toLowerCase()}`),
        ),
    ) ?? null
  );
};

/** Load the language support for `path`; empty until it has loaded. */
export const useCodeLanguage = (path: string): Extension[] => {
  const [extensions, setExtensions] = useState<Extension[]>([]);

  useEffect(() => {
    let active = true;
    setExtensions([]);
    const description = findCodeLanguage(path);
    if (description) {
      void description.load().then((support) => {
        if (active) setExtensions([support]);
      });
    }
    return () => {
      active = false;
    };
  }, [path]);

  return extensions;
};
