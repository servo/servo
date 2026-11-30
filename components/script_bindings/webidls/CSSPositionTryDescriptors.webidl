/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

// https://drafts.csswg.org/css-anchor-position/#om-position-try
[Exposed=Window, Pref="layout_css_anchor_positioning_enabled"]
interface CSSPositionTryDescriptors : CSSStyleDeclaration {
  [SetterThrows] attribute CSSOMString margin;
  [SetterThrows] attribute CSSOMString marginTop;
  [SetterThrows] attribute CSSOMString marginRight;
  [SetterThrows] attribute CSSOMString marginBottom;
  [SetterThrows] attribute CSSOMString marginLeft;
  [SetterThrows] attribute CSSOMString marginBlock;
  [SetterThrows] attribute CSSOMString marginBlockStart;
  [SetterThrows] attribute CSSOMString marginBlockEnd;
  [SetterThrows] attribute CSSOMString marginInline;
  [SetterThrows] attribute CSSOMString marginInlineStart;
  [SetterThrows] attribute CSSOMString marginInlineEnd;
  [SetterThrows] attribute CSSOMString margin-top;
  [SetterThrows] attribute CSSOMString margin-right;
  [SetterThrows] attribute CSSOMString margin-bottom;
  [SetterThrows] attribute CSSOMString margin-left;
  [SetterThrows] attribute CSSOMString margin-block;
  [SetterThrows] attribute CSSOMString margin-block-start;
  [SetterThrows] attribute CSSOMString margin-block-end;
  [SetterThrows] attribute CSSOMString margin-inline;
  [SetterThrows] attribute CSSOMString margin-inline-start;
  [SetterThrows] attribute CSSOMString margin-inline-end;
  [SetterThrows] attribute CSSOMString inset;
  [SetterThrows] attribute CSSOMString insetBlock;
  [SetterThrows] attribute CSSOMString insetBlockStart;
  [SetterThrows] attribute CSSOMString insetBlockEnd;
  [SetterThrows] attribute CSSOMString insetInline;
  [SetterThrows] attribute CSSOMString insetInlineStart;
  [SetterThrows] attribute CSSOMString insetInlineEnd;
  [SetterThrows] attribute CSSOMString top;
  [SetterThrows] attribute CSSOMString left;
  [SetterThrows] attribute CSSOMString right;
  [SetterThrows] attribute CSSOMString bottom;
  [SetterThrows] attribute CSSOMString inset-block;
  [SetterThrows] attribute CSSOMString inset-block-start;
  [SetterThrows] attribute CSSOMString inset-block-end;
  [SetterThrows] attribute CSSOMString inset-inline;
  [SetterThrows] attribute CSSOMString inset-inline-start;
  [SetterThrows] attribute CSSOMString inset-inline-end;
  [SetterThrows] attribute CSSOMString width;
  [SetterThrows] attribute CSSOMString minWidth;
  [SetterThrows] attribute CSSOMString maxWidth;
  [SetterThrows] attribute CSSOMString height;
  [SetterThrows] attribute CSSOMString minHeight;
  [SetterThrows] attribute CSSOMString maxHeight;
  [SetterThrows] attribute CSSOMString blockSize;
  [SetterThrows] attribute CSSOMString minBlockSize;
  [SetterThrows] attribute CSSOMString maxBlockSize;
  [SetterThrows] attribute CSSOMString inlineSize;
  [SetterThrows] attribute CSSOMString minInlineSize;
  [SetterThrows] attribute CSSOMString maxInlineSize;
  [SetterThrows] attribute CSSOMString min-width;
  [SetterThrows] attribute CSSOMString max-width;
  [SetterThrows] attribute CSSOMString min-height;
  [SetterThrows] attribute CSSOMString max-height;
  [SetterThrows] attribute CSSOMString block-size;
  [SetterThrows] attribute CSSOMString min-block-size;
  [SetterThrows] attribute CSSOMString max-block-size;
  [SetterThrows] attribute CSSOMString inline-size;
  [SetterThrows] attribute CSSOMString min-inline-size;
  [SetterThrows] attribute CSSOMString max-inline-size;
  [SetterThrows] attribute CSSOMString placeSelf;
  [SetterThrows] attribute CSSOMString alignSelf;
  [SetterThrows] attribute CSSOMString justifySelf;
  [SetterThrows] attribute CSSOMString place-self;
  [SetterThrows] attribute CSSOMString align-self;
  [SetterThrows] attribute CSSOMString justify-self;
  [SetterThrows] attribute CSSOMString positionAnchor;
  [SetterThrows] attribute CSSOMString position-anchor;
  [SetterThrows] attribute CSSOMString positionArea;
  [SetterThrows] attribute CSSOMString position-area;
};
