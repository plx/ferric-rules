; `initial-fact` belongs to MAIN. A does not import it, so that its pattern names a
; relation of A, which has no fact. A rule without patterns fires in any module.
(defmodule MAIN (export ?ALL))
(defmodule A)
(defrule A::pattern (initial-fact) => (printout t "A pattern" crlf))
(defrule A::none (declare (salience -1)) => (printout t "A none" crlf))
(defmodule B (import MAIN deftemplate initial-fact))
(defrule B::pattern (initial-fact) => (printout t "B pattern" crlf))
(defrule MAIN::start => (focus A B))
