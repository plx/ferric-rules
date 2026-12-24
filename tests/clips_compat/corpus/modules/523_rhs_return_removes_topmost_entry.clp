; The topmost entry of the rule's own module goes, even below another module.
(defmodule A)
(defmodule B)
(defrule A::r => (focus B) (return 3))
(defrule A::later (declare (salience -10)) => (printout t "later" crlf))
(defrule B::s => (printout t "s " (get-focus-stack) crlf))
(defrule MAIN::m => (focus A B A))
(defrule MAIN::end (declare (salience -10)) => (printout t "end " (get-focus-stack) crlf))
