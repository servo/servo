/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

// https://drafts.csswg.org/css-font-loading/#fontfacesetloadevent
dictionary FontFaceSetLoadEventInit : EventInit {
  sequence<FontFace> fontfaces = [];
};

[Exposed=(Window,Worker), Pref="dom_fontface_enabled"]
interface FontFaceSetLoadEvent : Event {
  constructor(DOMString type, optional FontFaceSetLoadEventInit eventInitDict = {});
  // WebIDL needs to support FrozenArray & SameObject
  // [SameObject] readonly attribute FrozenArray<FontFace> fontfaces;
  readonly attribute any fontfaces;
};

enum FontFaceSetLoadStatus { "loading" , "loaded" };

// https://drafts.csswg.org/css-font-loading/#FontFaceSet-interface
[Exposed=(Window,Worker)]
interface FontFaceSet : EventTarget {
  // constructor(sequence<FontFace> initialFaces);

  [Pref="dom_fontface_enabled"]
  setlike<FontFace>;
  [Pref="dom_fontface_enabled", Throws]
  FontFaceSet add(FontFace font);
  [Pref="dom_fontface_enabled"]
  boolean delete(FontFace font);
  [Pref="dom_fontface_enabled"]
  undefined clear();

  // events for when loading state changes
  [Pref="dom_fontface_enabled"]
  attribute EventHandler onloading;
  [Pref="dom_fontface_enabled"]
  attribute EventHandler onloadingdone;
  [Pref="dom_fontface_enabled"]
  attribute EventHandler onloadingerror;

  // check and start loads if appropriate
  // and fulfill promise when all loads complete
  [Pref="dom_fontface_enabled"]
  Promise<sequence<FontFace>> load(DOMString font, optional DOMString text = " ");

  // return whether all fonts in the fontlist are loaded
  // (does not initiate load if not available)
  [Pref="dom_fontface_enabled",Throws]
  boolean check(DOMString font, optional DOMString text = " ");

  // async notification that font loading and layout operations are done
  readonly attribute Promise<FontFaceSet> ready;

  // loading state, "loading" while one or more fonts loading, "loaded" otherwise
  [Pref="dom_fontface_enabled"]
  readonly attribute FontFaceSetLoadStatus status;
};
