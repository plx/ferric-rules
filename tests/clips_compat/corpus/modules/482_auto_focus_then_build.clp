; An auto-focus push changes the current module in the middle of the rule whose
; assertion caused it.
(defmodule MAIN (export ?ALL))
(deftemplate go)
(defmodule A (import MAIN ?ALL))
(defrule A::a0 (declare (auto-focus TRUE)) (go) => (printout t "a0" crlf))
(defrule MAIN::start =>
  (assert (go))
  (build "(defrule newr (go) => (printout t \"newr\" crlf))")
  (printout t (get-defrule-list) crlf))
(defrule MAIN::end (declare (salience -10)) => (printout t "end " (get-defrule-list) crlf))
