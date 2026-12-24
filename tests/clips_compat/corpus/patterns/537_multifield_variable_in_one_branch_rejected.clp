; What follows an or sees the variables of each branch, and a not those before it.
(deftemplate t (slot s) (multislot m))
(defrule r (or (o $?y) (t (m $?y))) (not (t (s :(eq 1 1)&$?y))) =>)
