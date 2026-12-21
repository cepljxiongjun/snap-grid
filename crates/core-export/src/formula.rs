use core_models::{FormulaDisplayMode, FormulaDocument};
use latex2mathml::DisplayStyle;

use crate::ExportError;

/// Formats a [`FormulaDocument`] as delimited LaTeX (`$...$` or `$$...$$`).
pub fn export_formula_latex(formula: &FormulaDocument) -> String {
    let body = formula.latex.trim();
    match formula.display_mode {
        FormulaDisplayMode::Inline => format!("${body}$"),
        FormulaDisplayMode::Block => format!("$$\n{body}\n$$"),
    }
}

/// Converts a [`FormulaDocument`]'s LaTeX payload into Word-compatible MathML via [`latex2mathml`].
pub fn export_formula_mathml(formula: &FormulaDocument) -> Result<String, ExportError> {
    if let Some(cached) = &formula.mathml {
        return Ok(ensure_mathml_xmlns(cached));
    }

    let style = match formula.display_mode {
        FormulaDisplayMode::Inline => DisplayStyle::Inline,
        FormulaDisplayMode::Block => DisplayStyle::Block,
    };

    let raw = latex2mathml::latex_to_mathml(&formula.latex, style)
        .map_err(|err| ExportError::MathMl(err.to_string()))?;
    Ok(ensure_mathml_xmlns(&raw))
}

/// Ensures the `<math>` root element carries the W3C MathML namespace required by Microsoft Word.
fn ensure_mathml_xmlns(mathml: &str) -> String {
    if mathml.contains("xmlns=\"http://www.w3.org/1998/Math/MathML\"") {
        return mathml.to_owned();
    }
    mathml.replacen(
        "<math",
        "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"",
        1,
    )
}

/// Converts a [`FormulaDocument`]'s LaTeX payload into Typst math syntax via [`mitex`].
pub fn export_formula_typst(formula: &FormulaDocument) -> Result<String, ExportError> {
    if let Some(cached) = &formula.typst {
        return Ok(cached.clone());
    }

    mitex::convert_math(&formula.latex, None).map_err(ExportError::Typst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_latex_to_mathml_and_typst() {
        let doc = FormulaDocument::from_latex(r"\frac{a}{b} = c^2", FormulaDisplayMode::Block);

        let latex = export_formula_latex(&doc);
        assert!(latex.starts_with("$$"));

        let mathml = export_formula_mathml(&doc).expect("mathml conversion should succeed");
        assert!(mathml.contains("<math"));
        assert!(mathml.contains("xmlns=\"http://www.w3.org/1998/Math/MathML\""));
        assert!(mathml.contains("<mfrac>"));

        let typst = export_formula_typst(&doc).expect("typst conversion should succeed");
        assert!(!typst.trim().is_empty());
    }
}
