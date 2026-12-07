<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <!-- Template matching * with direct matching.
       Because the match pattern has no name, it is stored in style->elemMatch
       rather than style->templatesHash.
       Without xsltNormalizeCompSteps(style->elemMatch, ...) in
       xsltFixImportedCompSteps, its cache slot is not normalized and
       remains at slot 2, colliding with the outer stylesheet. -->
  <xsl:template match="*[true()][true()]" mode="prime">P</xsl:template>
</xsl:stylesheet>
