<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <!-- Exercises the while (comp != NULL) loop in xsltNormalizeCompSteps.
       1. prime.xsl allocates 12 extras (slots 0..11), its extrasNr = 12.
       2. inner.xsl allocates 12 extras (slots 0..11), normalized to [12..23] with
          cache slot at 14.  Its extrasNr = 24.
       3. outer.xsl has a union pattern. Branch 1 ("dummy[true()][true()]") uses
          slots 0..11. Branch 2 ("n[true()][$b]") uses slot 14.
          Without the while (comp != NULL) loop in xsltNormalizeCompSteps, branch 2
          is not normalized and remains at slot 14, colliding with inner.xsl.
       4. $a first matches mode="inner" on the source document, leaving a cached
          object at slot 14. $a then runs outer on doc2. Outer reads the cached
          object at slot 14, then evaluates $b. $b matches mode="inner" on doc3,
          which frees and replaces slot 14. Outer resumes and frees the stale
          object at slot 14 -> heap-use-after-free crash. -->
  <xsl:import href="xslt-number-reentrancy-import-prime.xsl"/>
  <xsl:import href="xslt-normalize-comp-steps-union-inner.xsl"/>
  <xsl:import href="xslt-normalize-comp-steps-union-outer.xsl"/>
  <xsl:output method="html"/>
  <xsl:variable name="a">
    <xsl:apply-templates select="/r/n" mode="inner"/>
    <xsl:for-each select="document('xslt-number-reentrancy-doc2.xml')/r/n">
      <xsl:call-template name="outer"/>
    </xsl:for-each>
  </xsl:variable>
  <xsl:variable name="b">
    <xsl:apply-templates select="document('xslt-number-reentrancy-doc3.xml')/r/n" mode="inner"/>
  </xsl:variable>
  <xsl:template match="/">
    <html><body><xsl:value-of select="$a"/><xsl:value-of select="$b"/></body></html>
  </xsl:template>
</xsl:stylesheet>
