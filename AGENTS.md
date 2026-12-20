# VELA language design principles

Authors describe what they want to see. The compiler chooses how to implement it. Reuse existing SVG or JavaScript syntax whenever it can express the concept.

Maintain a single set of current language rules. `!vela` records the source version only. Do not gate new features by version or maintain parallel implementations.

VELA targets six qualities. Keep programs compact, expressive, observable, editable, verifiable and zero-shot friendly.

Evaluate language changes along these dimensions.

- **Expressiveness** What visual tasks become easier? Show a concrete work or a minimal example.
- **Source cost** How many extra tokens does the model need to generate for the same visual task?
- **Learning cost** How much guidance does the model need before it can use this capability correctly? Count the relevant Skill pages, examples and Model Guide text.
- **Observability** Can an author trace an emitted object, sample or failed claim back to its inputs and source?
- **Editing cost** How much context must the model read and rewrite to change one instance without changing its siblings?
- **Verification cost** How many calls and tokens does it take to check the intended result and detect unintended changes?

Use the same tokenizer and counting rules for comparisons. Report the measurement conditions. Distinguish final source tokens, visible session text and compiled output size.

Aim for substantial gains in expressiveness with negligible source and learning costs. Automatic continuous interpolation and adaptive sampling around occlusions are good examples. Authors describe objects, cameras and motion as usual. The compiler selects an interpolation method based on visibility and adds samples near occlusion changes. Avoid introducing extra keywords or switches for these internal choices.
