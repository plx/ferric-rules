; An error leaves an empty multifield for several values, and FALSE if the
; initializer fails.
(deffacts d (ready))
(defglobal ?*g* = 7 ?*h* = (if (any-factp ((?f ready)) TRUE) then (div 1 0) else 5))
(defrule r => (bind ?*g* 1 (div 1 0) 2) (printout t "never" crlf))
