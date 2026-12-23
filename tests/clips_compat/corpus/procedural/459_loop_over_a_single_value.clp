; `progn$` and `foreach` need a multifield. Any other value stops the evaluation
; before the body runs, at the prompt, in a callable and in a rule.
(defglobal ?*g* = abc)
(deffunction named (?x) (progn$ (?v ?x) (printout t "named " ?v crlf)) (printout t "after" crlf))
(deffunction unnamed (?x) (progn$ ?x (printout t "unnamed" crlf)) (printout t "after" crlf))
(deffunction each (?x) (foreach ?v ?x do (printout t "each " ?v crlf)) (printout t "after" crlf))
(deffacts d (n 3))
(defrule fields (declare (salience 1)) =>
  (named (create$ 1)) (unnamed (create$ 1)) (each (create$ 1)) (each (create$)))
(defrule single (n ?x) => (progn$ ?x (printout t "body ")) (printout t "after" crlf))
(defrule skipped (declare (salience -1)) => (printout t "next run" crlf))
