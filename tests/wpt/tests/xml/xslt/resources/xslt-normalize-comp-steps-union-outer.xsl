<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <!-- Exercises while (comp != NULL) in xsltNormalizeCompSteps:
       The first branch "dummy[true()][true()]" allocates 12 extras (slots 0..11).
       The second branch "n[true()][$b]" allocates direct match cache at slot 14.
       Without the while (comp != NULL) loop in xsltNormalizeCompSteps, branch 2
       is not normalized and remains at slot 14, which collides with inner.xsl. -->
  <xsl:template name="outer">
    <xsl:number count="dummy[true()][true()] | n[true()][$b]" level="single"/>
  </xsl:template>
</xsl:stylesheet>
