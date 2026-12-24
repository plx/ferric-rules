(defglobal ?*g* = 1)
(deffacts data (item 1 2 3))
(defrule constants
   (declare (salience 3))
   =>
   5 -1.5 "text" word [name] ?*g* => <- = :
   (printout t "constants" crlf)
   nil)
(defrule variables
   (declare (salience 2))
   ?fact <- (item ?first $?rest)
   =>
   ?fact
   (printout t "first " ?first crlf)
   ?first $?rest ?rest
   (bind ?first 9)
   ?first
   (printout t "first " ?first " rest " ?rest crlf))
(defrule only-a-constant (declare (salience 1)) => done)
(defrule a-keyword-that-is-none
   =>
   (printout t "then") then (printout t " else") else (printout t " do") do (printout t crlf))
