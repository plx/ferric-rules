; Initializers can bind local variables, which the later ones of a group see.
(defglobal ?*a* = (progn (bind ?x 5) (+ ?x 1))
           ?*b* = (+ ?x 2)
           ?*c* = (progn (bind ?sum 0) (loop-for-count (?i 1 3) do (bind ?sum (+ ?sum ?i))) ?sum))
(defrule show => (printout t ?*a* " " ?*b* " " ?*c* crlf))
