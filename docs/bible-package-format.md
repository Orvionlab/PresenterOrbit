# Bible translation package format

Presenter Orbit imports local Bible translations as a strict JSON document. A package is a UTF-8 JSON file with this shape:

```json
{
  "schema": "presenter-orbit.bible-package",
  "version": 1,
  "translation": {
    "id": "sample-en",
    "name": "Sample English Translation",
    "abbreviation": "SET",
    "language": "en",
    "sourceUrl": "https://example.org/translation",
    "license": {
      "name": "Public domain",
      "url": "https://example.org/license",
      "notice": "Optional attribution or license notice."
    }
  },
  "books": [
    {
      "id": "GEN",
      "name": "Genesis",
      "chapters": [
        {
          "number": 1,
          "verses": [
            { "number": 1, "text": "Sample verse text." },
            { "number": 2, "text": "Another sample verse." }
          ]
        }
      ]
    }
  ]
}
```

The top-level fields and every nested object are strict: unknown fields are rejected. `schema` and `version` must be exactly `presenter-orbit.bible-package` and `1`. Translation IDs use lowercase ASCII letters and digits, with optional interior hyphens. Both URLs must use HTTPS. The license `notice` is optional.

Each book ID is a three-character USFM-style identifier of uppercase ASCII letters and digits (`GEN`, `TOB`, `1SA`, and `S3Y` are examples). Book IDs and names must be unique within their respective lists. Each book must contain chapters and each chapter must contain verses. Chapter and verse numbers are positive integers no greater than 200; verse text must be nonempty. Books, chapters, and verses may be partial or omit numbers. An explicitly numbered range crossing a missing verse returns an error. Whole chapters contain only their available verse numbers; the app never invents missing text. Parallel translations must contain the same requested verse numbers.

Packages may contain up to 200 books, 100,000 verses, and 20 MiB of JSON data. The app stores an installed copy in its application data and does not modify the source file.

## Free Bibles from eBible.org

**View → Bibles → translation menu → Manage Bibles → Add free Bibles** lists the freely redistributable translations of [eBible.org](https://ebible.org/), more than 1,200 texts in about 1,000 languages. The list is downloaded from `translations.csv` when it opens. It holds only texts that eBible.org marks as redistributable and downloadable under the public domain or a Creative Commons license; each row shows the contents and the license. A license with NC does not allow commercial use, and one with ND does not allow changes to the text.

The installer downloads the USFX archive of the chosen text. It reads the verses without notes, cross references and headings, and takes the book names in the language of the translation from `BookNames.xml`. Verses that the edition joins, such as 17-18, are stored under the first number. Books outside the 66-book canon are included when the catalog lists them for that edition. The package keeps the source and license. A text that is not in the public domain gets its copyright line and license as the license notice, which appears with the reference on each slide.

The list and an installation require a network connection; subsequent passage lookup, search, and slide generation run locally. An existing translation ID is never overwritten. Removing an installed package leaves the original import file and already-generated presentations intact.

## Translation order

**Manage Bibles** lists the installed packages. The last entry of the translation menu opens it in a window of its own. Drag a row to change the order; the translation menus follow it, and the first translation is chosen when the Bible workspace opens. The order is stored next to the packages in the file `translation-order`. A newly installed package comes after the ordered ones.

## Bible workspace

**View → Bibles** replaces the browser and slide area with the Bible workspace. The preview panel and the media bin remain. Click a verse for the start of the passage and Shift-click another for its end, also in another chapter of the same book. The search field accepts a reference such as `John 3:16-4:2`, `1 cor 13` or `ps 23`: book names, book IDs and the start of a book name are accepted, with or without accents. Any other text searches the translation; every entered term must match, ignoring letter case, accents, vowel marks and punctuation, and results come in pages of 100 verses.

The slides of the passage appear immediately and are not stored in the workspace:

- **Live mode** puts a chosen verse or slide on air. While it is on, a changed setting replaces the slide on air by the one with the same verse. Next and previous walk through the slides of the passage. Turning live mode off leaves the output as it is.
- **Add to current** adds the slides to the end of the selected presentation, or stores them as a new presentation in a library or playlist. Stored slides are independent of the installed packages.

Choose up to eight translations for a parallel passage. Their requested verse numbering must match; mismatched numbering produces an explicit error. A passage has 1–500 verses from a range spanning at most eleven chapters.

The scripture uses the largest free Text object of the chosen theme layout for each translation, or the object chosen for it. Parallel layouts require enough separate Text objects. The reference uses a chosen Text object, or a built-in band at the bottom of the slide. Other Text objects of the layout stay empty, except linked text such as clocks. Verse numbers, the translation name, the verses per slide and the reference placement are configurable. Any package license notice remains attached to its text.

With automatic verses per slide, the generator packs whole verses into successive slides using the native renderer's wrapped font metrics. Text that does not fit is set in a smaller size, down to 30% of the theme size; a verse that still does not fit produces an error. Text is never silently truncated.
