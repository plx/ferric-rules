; In CLIPS, A and B each have a relation `p` with facts of its own.
(defmodule A)
(deffacts A::d (p a))
(defrule A::ra (p ?x) => (printout t "A sees " ?x crlf))
(defmodule B)
(deffacts B::d (p b))
(defrule B::rb (p ?x) => (printout t "B sees " ?x crlf))
