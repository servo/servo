<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <!-- Exercises xsltNormalizeCompSteps(style->elemMatch, ...) in
       xsltFixImportedCompSteps.
       1. outer.xsl (imported first) allocates 12 extras (slots 0..11) for xsl:number,
          with cache slot at 2. Its extrasNr = 12.
       2. elem-match-outer.xsl matches "*[true()][true()]" which is stored in
          style->elemMatch (slots 0..11, cache slot at 2).
          Without xsltNormalizeCompSteps(style->elemMatch, ...) in xsltFixImportedCompSteps,
          its cache slot is not normalized and remains at 2, colliding with outer.xsl.
       3. $a first matches mode="prime" on the source document, leaving a cached
          object at slot 2. $a then runs outer on doc2. Outer reads the cached
          object at slot 2, then evaluates $b. $b matches mode="prime" on doc3,
          which frees and replaces slot 2. Outer resumes and frees the stale
          object at slot 2 -> heap-use-after-free crash. -->
  <xsl:import href="xslt-number-reentrancy-import-outer.xsl"/>
  <xsl:import href="xslt-fix-imported-elem-match-outer.xsl"/>
  <xsl:output method="html"/>
  <xsl:variable name="a">
    <xsl:apply-templates select="/r/n" mode="prime"/>
    <xsl:for-each select="document('xslt-number-reentrancy-doc2.xml')/r/n">
      <xsl:call-template name="outer"/>
    </xsl:for-each>
  </xsl:variable>
  <xsl:variable name="b">
    <xsl:apply-templates select="document('xslt-number-reentrancy-doc3.xml')/r/n" mode="prime"/>
  </xsl:variable>
  <xsl:template match="/">
    <html><body><xsl:value-of select="$a"/><xsl:value-of select="$b"/></body></html>
  </xsl:template>
</xsl:stylesheet>
