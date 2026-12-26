; A top-level assertion uses the current module. A focus changes it, and so does an
; assertion that activates a rule with auto-focus.
(defmodule MAIN (export deftemplate go))
(defrule MAIN::see (n ?x) => (printout t "MAIN " ?x crlf))
(defrule MAIN::go (go) =>)
(defmodule A (import MAIN deftemplate go))
(defrule A::see (n ?x) => (printout t "A " ?x crlf))
(defrule A::go (declare (auto-focus TRUE)) (go) => (printout t "A go" crlf))
