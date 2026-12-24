; CLIPS retracts the old facts of a reset one at a time. When (q) has gone and (p)
; is still there, `w` is active for a moment and focuses its module. The activation
; goes with (p), but the focus stays, so the second run fires `plain`.
(defmodule A)
(deffacts A::d (q) (p))
(defrule A::w (declare (auto-focus TRUE)) (p) (not (q)) => (printout t "w" crlf))
(defrule A::plain (p) => (printout t "plain" crlf))
