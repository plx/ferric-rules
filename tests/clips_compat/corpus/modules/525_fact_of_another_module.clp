; In CLIPS, A and MAIN each have a relation `go`, since neither imports that of the
; other. The fact of MAIN does not activate the rule of A.
(defmodule A)
(defrule A::r (go) => (printout t "A fires" crlf))
(deffacts MAIN::d (go))
