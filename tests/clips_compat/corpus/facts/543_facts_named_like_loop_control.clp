; Relations and slots may have these names.
(deftemplate w (slot return) (multislot break))
(deffacts d
  (return 1)
  (w (return 5) (break 1 2))
  (r (assert (w (return 6)))))
(defrule relation (return ?x) => (printout t "return " ?x crlf))
(defrule slots (w (return ?x) (break $?y)) => (printout t "slots " ?x " " ?y crlf))
