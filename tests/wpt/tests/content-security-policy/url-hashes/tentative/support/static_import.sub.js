// Imports the URL string given in the script_url parameter with a static
// import. If it's allowed, the imported script tells the document that it ran,
// or in a worklet, adding this module succeeds. Otherwise loading this module
// fails, and the document reports the violation.
import '{{GET[script_url]}}';
