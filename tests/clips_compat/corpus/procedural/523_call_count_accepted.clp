; expand$ settles the number of arguments only when the call runs, and a
; function that is defined again can have other parameters than its callers use.
(deffunction f (?a ?b) (create$ ?a ?b))
(deffunction v (?a $?b) (create$ ?a ?b))
(deffunction caller () (f 1 2))
(defrule r (declare (salience 1)) =>
  (printout t (f (expand$ (create$ 1 2))) (f 1 (expand$ (create$ 2))) (v 1) (v 1 2 3) (caller) crlf))
(defrule s => (printout t (f (expand$ (create$ 1 2 3))) crlf))
